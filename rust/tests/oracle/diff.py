#!/usr/bin/env python3
"""Runs the Java and Rust programs on random inputs and compares the results.

See README.md in this directory.
"""

import argparse
import collections
import concurrent.futures
import math
import os
import random
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

CRATE = Path(__file__).resolve().parents[2]
JAVA_FLAGS = [
    "-XX:+UnlockDiagnosticVMOptions",
    "-XX:DisableIntrinsic=_dlog,_dexp,_dpow",
    "-Xmx512m",
]
# Messages with which Java gives up while still exiting successfully.
JAVA_FAILURES = (
    "Inference interrupted",
    "vcfrdr is null",
    "Contigs are null",
    "Required options are missing",
    "Option parameter missing",
    "Exception in thread",
)
CONTIGS = ["chr1", "chr2", "chr3", "chrX"]
BASES = "ACGT"


def pick(rng, weighted):
    values, weights = zip(*weighted)
    return rng.choices(values, weights)[0]


class Case:
    """One random set of input files and options.

    `odd` cases may contain records that make a run fail; the others only use
    data that both programs should get through.
    """

    def __init__(self, seed):
        self.rng = rng = random.Random(seed)
        self.seed = seed
        self.odd = rng.random() < 0.2
        count = pick(rng, [(1, 2), (2, 2), (4, 2), (5, 3), (8, 3), (12, 1)])
        self.samples = [f"S{i}" for i in rng.sample(range(100), count)]
        self.contigs = sorted(rng.sample(CONTIGS, rng.randint(1, 4)), key=CONTIGS.index)
        self.version = pick(rng, [("VCFv4.2", 8), ("VCFv4.1", 1), ("VCFv4.3", 1)])
        self.likelihood = pick(rng, [("PL", 6), ("GL", 2), (None, 2), ("both", 1)])
        self.positions = {}
        self.records = []
        for contig in self.contigs:
            self.contig_records(contig)

    # -- variant data --------------------------------------------------

    def contig_records(self, contig):
        rng = self.rng
        sites = pick(rng, [(1, 1), (2, 1), (rng.randint(3, 40), 4), (rng.randint(40, 400), 5)])
        position = rng.randint(1, 5000)
        step = pick(rng, [(20, 2), (2000, 5), (200000, 2)])
        # Per sample: whether the current stretch is autozygous.
        autozygous = [rng.random() < 0.5 for _ in self.samples]
        switch = rng.choice([0.01, 0.05, 0.2])
        positions = self.positions.setdefault(contig, [])
        for _ in range(sites):
            autozygous = [a != (rng.random() < switch) for a in autozygous]
            self.records.append(self.record(contig, position, autozygous))
            positions.append(position)
            if rng.random() > 0.03:
                position += rng.randint(1, step)

    def record(self, contig, position, autozygous):
        rng = self.rng
        ref = rng.choice(BASES)
        alt = rng.choice([b for b in BASES if b != ref])
        shape = pick(rng, [("snp", 80), ("indel", 5), ("mnp", 1), ("star", 2), ("symbolic", 2),
                           ("multi", 3), ("none", 2), ("dotfirst", 1), ("lower", 1)])
        if shape == "indel":
            ref, alt = rng.choice([(ref + "A", ref), (ref, ref + "TT")])
        elif shape == "mnp":
            ref, alt = "AC", "GT"
        elif shape == "star":
            alt = "*"
        elif shape == "symbolic":
            alt = rng.choice(["<NON_REF>", "<DEL>"])
        elif shape == "multi":
            alt = ",".join(rng.sample([b for b in BASES if b != ref], 2))
        elif shape == "none":
            alt = "."
        elif shape == "dotfirst":
            alt = ".," + alt
        elif shape == "lower":
            ref, alt = ref.lower(), alt.lower()
        alleles = 1 + len([a for a in alt.split(",") if a != "."])

        filters = pick(rng, [("PASS", 70), (".", 20), ("LowQual", 5), ("PASS;q", 1)])
        info = pick(rng, [(".", 3), (f"AF={rng.random():.4f}", 5), (f"AC=1;AF={rng.random():.3g}", 2),
                          ("DB", 1), ("AF=0", 1), ("AF=1", 1), ("DP=3;AF=1e-3", 1)])
        if self.odd and rng.random() < 0.01:
            info = rng.choice(["AF=.", "AF=0.1,0.2", "AF", "AF=x", "AF="])

        optional = [k for k in ("AD", "DP", "GQ", "FT") if rng.random() < 0.6]
        if self.likelihood == "both":
            optional += ["GL", "PL"]
        elif self.likelihood:
            optional.append(self.likelihood)
        rng.shuffle(optional)
        keys = ["GT"] + optional

        maf = rng.random() ** 2
        columns = []
        for index in range(len(self.samples)):
            columns.append(self.genotype(keys, alleles, maf, autozygous[index]))
        quality = rng.choice([".", "30", "12.5"])
        return "\t".join([contig, str(position), ".", ref, alt, quality, filters, info,
                          ":".join(keys)] + columns)

    def genotype(self, keys, alleles, maf, autozygous):
        rng = self.rng
        a = int(rng.random() < maf and alleles > 1)
        b = a if autozygous else int(rng.random() < maf and alleles > 1)
        if alleles > 2 and rng.random() < 0.3:
            b = 2
        gt = f"{a}{rng.choice(['/', '|'])}{b}"
        # Haploid calls only come with likelihoods in odd cases.
        haploid_allowed = self.odd or not self.likelihood
        special = pick(rng, [(None, 90), ("./.", 3), (".", 1), ("./1" if alleles > 1 else "./0", 1),
                             ("hap", 1 if haploid_allowed else 0)])
        if special == "hap":
            gt = str(a)
        elif special:
            gt = special
        values = [gt]
        for key in keys[1:]:
            if rng.random() < 0.03:
                values.append(".")
            elif key == "AD":
                total = rng.randint(0, 60)
                alt_share = {0: 0.02, 1: rng.random(), 2: 0.98}[a + (b > 0) if a < 2 else 2]
                alt = sum(rng.random() < alt_share for _ in range(total))
                value = f"{total - alt},{alt}"
                values.append(pick(rng, [(value, 95), ("0,0", 2), (str(total), 1), (".,.", 1)]))
            elif key == "DP":
                values.append(pick(rng, [(str(rng.randint(0, 60)), 20), ("-1", 1)]))
            elif key == "GQ":
                values.append(rng.choice(["99", "3", "12.7", "-1"]))
            elif key == "FT":
                values.append(pick(rng, [("PASS", 10), ("lowGQ", 2), ("a;b", 1)]))
            elif key in ("PL", "GL"):
                phred = [rng.randint(0, 90), rng.randint(0, 90), rng.randint(0, 600)]
                rng.shuffle(phred)
                if special != "hap" and rng.random() < 0.9:
                    phred[min(a + b, 2)] = 0
                count = 2 if special == "hap" else 3
                if self.odd and rng.random() < 0.003:
                    count = rng.choice([1, 2, 4])
                    phred = (phred + [7])[:count]
                    if rng.random() < 0.3:
                        phred[0] = -3
                phred = phred[:count]
                if key == "PL":
                    values.append(pick(rng, [(",".join(map(str, phred)), 95),
                                             (",".join("." * len(phred)), 2)]))
                else:
                    text = [f"{-p / 10 - rng.choice([0, 0, 0.05, 0.25]):.4g}" for p in phred]
                    values.append(pick(rng, [(",".join(text), 95),
                                             (",".join("." * len(phred)), 2)]))
        # Trailing values may be left out.
        while len(values) > 1 and rng.random() < 0.02:
            values.pop()
        return ":".join(values)

    def vcf_text(self):
        header = [f"##fileformat={self.version}",
                  '##INFO=<ID=AF,Number=A,Type=Float,Description="x">',
                  '##INFO=<ID=DB,Number=0,Type=Flag,Description="x, y">']
        for key, kind in [("GT", "String"), ("AD", "Integer"), ("DP", "Integer"), ("GQ", "Integer"),
                          ("FT", "String"), ("PL", "Integer"), ("GL", "Float")]:
            header.append(f'##FORMAT=<ID={key},Number=.,Type={kind},Description="x">')
        listed = list(self.contigs)
        if self.rng.random() < 0.2:
            listed.append("chrUn")  # declared without records
        if self.rng.random() < 0.1:
            self.rng.shuffle(listed)
        header += [f"##contig=<ID={c},length=250000000>" for c in listed]
        header.append("\t".join(["#CHROM", "POS", "ID", "REF", "ALT", "QUAL", "FILTER", "INFO",
                                 "FORMAT"] + self.samples))
        return "\n".join(header + self.records) + "\n"

    # -- files ----------------------------------------------------------

    def write_variants(self, directory, name, text, mode):
        """Writes `text` as plain, indexed or unindexed BGZF and returns the file name."""
        path = directory / name
        path.write_text(text)
        if mode == "plain":
            return name
        subprocess.run(["bgzip", "-f", str(path)], check=True)
        packed = name + ".gz"
        if mode in ("tbi", "csi"):
            preset = "bed" if name.endswith(".bed") else "vcf"
            flags = ["-C"] if mode == "csi" else []
            subprocess.run(["tabix", *flags, "-p", preset, str(directory / packed)], check=True)
        return packed

    def known_sites(self, directory):
        rng = self.rng
        kind = pick(rng, [(None, 10), ("bed", 4), ("vcf", 4), ("missing", 1)])
        if kind is None:
            return None
        if kind == "missing":
            return "nowhere.bed"
        covered = rng.sample(self.contigs, rng.randint(0, len(self.contigs)))
        share = rng.choice([0.2, 0.7, 1.0])
        sites = []
        for contig in self.contigs:
            if contig not in covered:
                continue
            chosen = {p for p in self.positions[contig] if rng.random() < share}
            chosen |= {rng.randint(1, max(self.positions[contig]) + 500) for _ in range(rng.randint(0, 5))}
            sites += [(contig, p) for p in sorted(chosen)]
        if not sites:
            sites = [("chrNone", 5)]
        if kind == "bed":
            text = "".join(f"{c}\t{p - 1}\t{p}\n" for c, p in sites)
            mode = pick(rng, [("plain", 3), ("tbi", 2)])
            return self.write_variants(directory, "known.bed", text, mode)
        lines = ["##fileformat=VCFv4.2"]
        lines += [f"##contig=<ID={c},length=250000000>" for c in self.contigs + ["chrNone"]]
        lines.append("#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO")
        lines += [f"{c}\t{p}\t.\tA\tG\t.\t.\t." for c, p in sites]
        mode = pick(rng, [("plain", 2), ("tbi", 2), ("gz", 1)])
        return self.write_variants(directory, "known.vcf", "\n".join(lines) + "\n", mode)

    def model_argument(self, directory):
        rng = self.rng
        name = pick(rng, [("ADM", 4), ("AFM", 4), ("MODELX", 2), ("MODELHW", 2), ("file", 4),
                          ("CUSTOM", 0.2), ("missing.model", 0.2 if self.odd else 0)])
        if name != "file":
            return name

        def row(values):
            return "\t".join(f"{v:.8g}" for v in values)

        def distribution(n):
            weights = [rng.random() ** 3 + 1e-6 for _ in range(n)]
            return [w / sum(weights) for w in weights]

        lines = ["Model-File",
                 f"HW\t{rng.choice(['TRUE', 'false'])}",
                 f"DIST\t{rng.choice(['true', 'FALSE'])}",
                 "START\t" + row(distribution(2)),
                 "EMROH\t" + row(distribution(3)),
                 "EMNORM\t" + row(distribution(3))]
        stay = [1 - 10 ** -rng.uniform(1, 6) for _ in range(2)]
        lines += ["TRANSROH\t" + row([stay[0], 1 - stay[0]]),
                  "TRANSNORM\t" + row([1 - stay[1], stay[1]]),
                  f"DEFAULTPROB\t{10 ** -rng.uniform(0.1, 3):.6g}",
                  f"NORMFACT\t{10 ** rng.uniform(2, 7):.6g}"]
        (directory / "custom.model").write_text("\n".join(lines) + "\n")
        return "custom.model"

    def arguments(self, directory):
        """Creates the input files in `directory` and returns the options."""
        rng = self.rng
        text = self.vcf_text()
        mode = pick(rng, [("plain", 4), ("tbi", 4), ("csi", 2), ("gz", 2)])
        if self.odd and mode in ("plain", "gz") and rng.random() < 0.05 and len(self.records) > 1:
            lines = text.rstrip("\n").split("\n")
            lines[-1], lines[-2] = lines[-2], lines[-1]
            text = "\n".join(lines) + "\n"
        variants = self.write_variants(directory, "in.vcf", text, mode)
        args = ["-hmm", self.model_argument(directory), "-V", variants, "-O", "out/res"]

        known = self.known_sites(directory)
        if known:
            args += ["-G", known]

        def maybe(probability, *values):
            if rng.random() < probability:
                args.extend(values)

        if rng.random() < 0.6:
            chosen = rng.sample(self.contigs, rng.randint(1, len(self.contigs)))
            if self.odd and rng.random() < 0.2:
                chosen.insert(rng.randrange(len(chosen) + 1), "chrUn")
            if rng.random() < 0.05:
                chosen.append(chosen[0])
            value = ",".join(chosen)
            if self.odd and rng.random() < 0.05:
                value = rng.choice(["hg19", ","])
            args += ["-C", value]
        maybe(0.3, "-AF", "AF")
        maybe(0.15, "-DefaultMAF")
        maybe(0.15, "-D", rng.choice(["0.4", "0.01", "0.9"]))
        maybe(0.2, "-split")
        maybe(0.2, "-F")
        maybe(0.2, "-S")
        maybe(0.15, "-GT", "30")
        maybe(0.2, "-ER", rng.choice(["30", "10", "0", "255", "256"] + (["300", "-1"] if self.odd else [])))
        maybe(0.3, "-AD", rng.choice(["0.2", "0.05", "0.45", "0"]))
        maybe(0.25, "-DT", rng.choice(["1", "10", "30"]))
        if rng.random() < 0.15:
            names = rng.sample(self.samples, rng.randint(1, len(self.samples)))
            if self.odd and rng.random() < 0.3:
                names.append("ghost")
                if rng.random() < 0.5:
                    names = ["ghost"]
            if rng.random() < 0.1:
                names.append(names[0])
            args += ["-SN", ",".join(names)]
        if rng.random() < 0.1:
            names = rng.sample(self.samples, rng.randint(0, len(self.samples))) + ["ghost", ""]
            rng.shuffle(names)
            (directory / "samples.txt").write_text("\n".join(names) + "\n")
            args += ["-SL", rng.choice(["samples.txt"] * 5 + ["absent.txt"])]
        maybe(0.25, "-MRL", rng.choice(["0", "1000", "100000"]))
        maybe(0.25, "-MSC", rng.choice(["0", "2", "10"]))
        maybe(0.25, "-Q", rng.choice(["0", "0.5", "0.99"]))
        if self.odd:
            maybe(0.03, "-MRL", "many")
        maybe(0.15, "-IncludeUnknowns")
        maybe(0.15, "-SZ")
        return args


def outputs(directory):
    return {p.name: p.read_text() for p in sorted((directory / "out").iterdir())}


def same_bed(java, rust, stats):
    a, b = java.splitlines(), rust.splitlines()
    if len(a) != len(b):
        return False
    for x, y in zip(a, b):
        if x == y:
            stats["lines"] += 1
            continue
        fx, fy = x.split("\t"), y.split("\t")
        if len(fx) != 6 or len(fy) != 6 or fx[:4] != fy[:4] or fx[5] != fy[5]:
            return False
        if not math.isclose(float(fx[4]), float(fy[4]), rel_tol=1e-9):
            return False
        stats["lines"] += 1
        stats["quality text differs"] += 1
    return True


def run(command, directory):
    return subprocess.run(command, cwd=directory, capture_output=True, text=True, timeout=120)


def run_case(seed, setup, keep):
    stats = collections.Counter()
    root = Path(tempfile.mkdtemp(prefix=f"rohmm-{seed}-", dir=setup["work"]))
    base = root / "inputs"
    base.mkdir()
    case = Case(seed)
    args = case.arguments(base)
    stale = [s for s in case.samples if case.rng.random() < 0.2]
    directories = []
    for name in ("java", "rust"):
        directory = root / name
        shutil.copytree(base, directory)
        (directory / "out").mkdir()
        for sample in stale:
            (directory / "out" / f"res_{sample}_ROH.bed").write_text("stale\n")
        directories.append(directory)
    java_dir, rust_dir = directories

    java = run(["java", *JAVA_FLAGS, "-jar", setup["jar"], *args], java_dir)
    rust = run([setup["binary"], *args], rust_dir)
    java_failed = java.returncode != 0 or any(m in java.stdout + java.stderr for m in JAVA_FAILURES)
    rust_failed = rust.returncode != 0
    problems = []
    if rust.returncode not in (0, 1):
        problems.append(f"Rust exit code {rust.returncode}")
    if java_failed != rust_failed:
        problems.append(f"failure: java={java_failed} rust={rust_failed}")
    java_out, rust_out = outputs(java_dir), outputs(rust_dir)
    if java_out.keys() != rust_out.keys():
        problems.append(f"files differ: {sorted(java_out.keys() ^ rust_out.keys())}")
    else:
        for name in java_out:
            if not same_bed(java_out[name], rust_out[name], stats):
                problems.append(f"content differs: {name}")
    stats["failed runs" if java_failed else "successful runs"] += 1

    # Compare what goes into and comes out of the HMM, bit for bit.
    if not java_failed and "-C" in args and "-SL" not in args:
        # The Java harness writes indexes too, so it gets the Java directory.
        classpath = f"{setup['classes']}{os.pathsep}{setup['jar']}"
        a = run(["java", *JAVA_FLAGS, "-cp", classpath, "rohmmcli.rohmm.Dump", *args], java_dir)
        b = run([setup["dump"], *args], rust_dir)
        if a.returncode == 0:
            stats["dumps compared"] += 1
            stats["dump lines"] += a.stdout.count("\n")
            if a.stdout != b.stdout:
                x, y = a.stdout.splitlines(), b.stdout.splitlines()
                first = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
                problems.append(f"dump differs at line {first}: java={x[first:first + 2]} "
                                f"rust={y[first:first + 2]} {b.stderr[-300:]}")

    if problems and keep:
        (root / "report.txt").write_text(
            "\n".join(problems) + f"\n\nargs: {' '.join(args)}\n\n== java\n{java.stdout}{java.stderr}"
            f"\n== rust\n{rust.stderr}")
    else:
        shutil.rmtree(root)
    return seed, problems, stats, args, str(root)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", required=True, type=Path, help="ROHMMCLI jar with dependencies")
    parser.add_argument("--cases", type=int, default=500)
    parser.add_argument("--seed", type=int, default=1, help="first case number")
    parser.add_argument("--keep", action="store_true", help="keep the files of differing cases")
    parser.add_argument("--work", type=Path, help="directory for temporary files")
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    options = parser.parse_args()

    subprocess.run(["cargo", "build", "--release", "--bins", "--examples"], cwd=CRATE, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", CRATE / "target")).resolve() / "release"
    work = Path(tempfile.mkdtemp(prefix="rohmm-diff-", dir=options.work))
    classes = work / "classes"
    jar = str(options.jar.resolve())
    subprocess.run(["javac", "-nowarn", "-cp", jar, "-d", str(classes),
                    str(CRATE / "tests/oracle/Dump.java")], check=True)
    setup = {"jar": jar, "work": str(work), "classes": str(classes),
             "binary": str(target / "rohmmcli"), "dump": str(target / "examples/dump")}

    totals = collections.Counter()
    differing = []
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        seeds = range(options.seed, options.seed + options.cases)
        for seed, problems, stats, args, root in pool.map(
                lambda s: run_case(s, setup, options.keep), seeds):
            totals.update(stats)
            if problems:
                differing.append(seed)
                if len(differing) <= 12:
                    print(f"case {seed}: {problems}\n  args: {' '.join(args)}")
                    if options.keep:
                        print(f"  files: {root}")

    print(f"\n{options.cases} cases, {len(differing)} differing: {differing[:40]}")
    for key, value in sorted(totals.items()):
        print(f"  {key}: {value}")
    if not (differing and options.keep):
        shutil.rmtree(work)
    sys.exit(1 if differing else 0)


if __name__ == "__main__":
    main()
