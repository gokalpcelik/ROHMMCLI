//! Reading plain and BGZF-compressed text, with optional TBI/CSI random
//! access. Nothing is ever written next to the input files.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use noodles_bgzf as bgzf;
use noodles_csi::binning_index::{
    self, BinningIndex, index::reference_sequence::Index as ReferenceIndex,
};

use crate::vcf::Header;

pub struct LineReader {
    inner: Box<dyn BufRead>,
    buffer: Vec<u8>,
}

impl LineReader {
    fn new(inner: Box<dyn BufRead>) -> Self {
        Self {
            inner,
            buffer: Vec::new(),
        }
    }

    pub fn open(path: &Path, compressed: bool) -> Result<Self> {
        let file = open_file(path)?;
        Ok(if compressed {
            Self::new(Box::new(bgzf::io::Reader::new(file)))
        } else {
            Self::new(Box::new(BufReader::with_capacity(1 << 16, file)))
        })
    }

    /// The next line without its terminator.
    pub fn next_line(&mut self) -> Result<Option<Cow<'_, str>>> {
        self.buffer.clear();
        if self.inner.read_until(b'\n', &mut self.buffer)? == 0 {
            return Ok(None);
        }
        if self.buffer.last() == Some(&b'\n') {
            self.buffer.pop();
        }
        if self.buffer.last() == Some(&b'\r') {
            self.buffer.pop();
        }
        Ok(Some(String::from_utf8_lossy(&self.buffer)))
    }
}

fn open_file(path: &Path) -> Result<File> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    if file.metadata()?.is_dir() {
        bail!("{} is a directory", path.display());
    }
    Ok(file)
}

/// The first virtual position of every contig that has records.
fn contig_offsets<I>(index: &binning_index::Index<I>) -> Result<HashMap<String, u64>>
where
    I: ReferenceIndex,
{
    let header = index.header().context("the index holds no contig names")?;
    let mut offsets = HashMap::new();
    for (name, sequence) in header
        .reference_sequence_names()
        .iter()
        .zip(index.reference_sequences())
    {
        let first = sequence
            .bins()
            .values()
            .flat_map(|bin| bin.chunks())
            .map(|chunk| u64::from(chunk.start()))
            .min();
        if let Some(offset) = first {
            offsets.insert(String::from_utf8_lossy(name.as_ref()).into_owned(), offset);
        }
    }
    Ok(offsets)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn load_index(path: &Path) -> Result<Option<HashMap<String, u64>>> {
    let tbi = with_suffix(path, ".tbi");
    if tbi.exists() {
        let index = noodles_tabix::fs::read(&tbi)
            .with_context(|| format!("cannot read index {}", tbi.display()))?;
        return contig_offsets(&index).map(Some);
    }
    let csi = with_suffix(path, ".csi");
    if csi.exists() {
        let index = noodles_csi::fs::read(&csi)
            .with_context(|| format!("cannot read index {}", csi.display()))?;
        return contig_offsets(&index).map(Some);
    }
    Ok(None)
}

/// A `.vcf` or `.vcf.gz` file with a parsed header.
pub struct VcfFile {
    path: PathBuf,
    compressed: bool,
    pub header: Header,
    offsets: Option<HashMap<String, u64>>,
}

impl VcfFile {
    pub fn open(path: &Path) -> Result<VcfFile> {
        let name = path.to_string_lossy();
        let compressed = if name.ends_with(".vcf.gz") {
            true
        } else if name.ends_with(".vcf") {
            false
        } else {
            bail!("{name} is not a .vcf or .vcf.gz file");
        };
        let mut reader = LineReader::open(path, compressed)?;
        let mut lines = Vec::new();
        while let Some(line) = reader.next_line()? {
            if !line.starts_with('#') {
                break;
            }
            let last = !line.starts_with("##");
            lines.push(line.into_owned());
            if last {
                break;
            }
        }
        let header = Header::parse(&lines)
            .with_context(|| format!("cannot read the VCF header of {name}"))?;
        let offsets = if compressed { load_index(path)? } else { None };
        Ok(VcfFile {
            path: path.to_path_buf(),
            compressed,
            header,
            offsets,
        })
    }

    /// Whether contigs can be read individually.
    pub fn is_indexed(&self) -> bool {
        self.offsets.is_some()
    }

    /// Calls `visit` for every data line, in file order.
    pub fn scan(&self, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
        let mut reader = LineReader::open(&self.path, self.compressed)?;
        while let Some(line) = reader.next_line()? {
            if !(line.is_empty() || line.starts_with('#')) {
                visit(&line)?;
            }
        }
        Ok(())
    }

    /// Calls `visit` for the lines of one contig until it returns `false`.
    /// The file must be indexed.
    pub fn query(&self, contig: &str, mut visit: impl FnMut(&str) -> bool) -> Result<()> {
        let offsets = self.offsets.as_ref().context("the VCF file has no index")?;
        let Some(&offset) = offsets.get(contig) else {
            return Ok(());
        };
        let mut inner = bgzf::io::Reader::new(open_file(&self.path)?);
        inner.seek(bgzf::VirtualPosition::from(offset))?;
        let mut reader = LineReader::new(Box::new(inner));
        let mut found = false;
        while let Some(line) = reader.next_line()? {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.split('\t').next() == Some(contig) {
                found = true;
                if !visit(&line) {
                    break;
                }
            } else if found {
                break;
            }
        }
        Ok(())
    }
}

/// Checks that records are grouped by contig and sorted by position, which an
/// index would otherwise guarantee.
#[derive(Default)]
pub struct SortCheck {
    seen: std::collections::HashSet<String>,
    contig: String,
    position: i32,
}

impl SortCheck {
    pub fn check(&mut self, contig: &str, position: i32) -> Result<()> {
        if contig != self.contig || self.seen.is_empty() {
            if !self.seen.insert(contig.to_string()) {
                bail!("the file is not sorted: contig {contig} appears in more than one block");
            }
            self.contig = contig.to_string();
        } else if position < self.position {
            bail!(
                "the file is not sorted: {contig}:{position} follows {contig}:{}",
                self.position
            );
        }
        self.position = position;
        Ok(())
    }
}
