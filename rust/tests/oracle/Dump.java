package rohmmcli.rohmm;

/**
 * Takes ROHMMCLI arguments and prints, bit for bit, what the HMM receives and
 * produces for each contig: sites, likelihoods, states and posteriors.
 */
public class Dump {
	private static String bits(double v) {
		return Long.toHexString(Double.doubleToLongBits(v));
	}

	public static void main(String[] args) throws Exception {
		OverSeer.START = System.currentTimeMillis();
		OverSeer.LOGLEVEL = -1;
		OverSeer.parseCommands(args);
		OverSeer.setHMMParams();
		OverSeer.setInputParams();
		final String[] contigs = OverSeer.setContigList();
		final String[] samples = OverSeer.setSampleNameList();
		OverSeer.input.samplenamearr = samples;
		OverSeer.input.setSampleSet();
		final java.io.PrintWriter out = new java.io.PrintWriter(
				new java.io.BufferedWriter(new java.io.OutputStreamWriter(System.out, "UTF-8")));
		for (final String contig : contigs) {
			OverSeer.input.setContig(contig);
			OverSeer.input.generateInput();
			OverSeer.input.setHMMInputs(OverSeer.hmm);
			final Integer[] positions = OverSeer.input.getInputDataNew().keySet().toArray(new Integer[0]);
			out.println("contig " + contig + " " + positions.length);
			for (int i = 0; i < positions.length; i++) {
				final VariantInfo site = OverSeer.hmm.VIs[i];
				out.print("site " + positions[i] + " " + bits(site.getAF()));
				for (int s = 0; s < samples.length; s++) {
					final int[] pl = site.getPL(s);
					out.print(" " + pl[0] + "," + pl[1] + "," + pl[2]);
				}
				out.println();
			}
			for (int s = 0; s < samples.length; s++) {
				OverSeer.hmm.setSampleIndex(s);
				final int[] states = Viterbi.getViterbiPath(OverSeer.hmm);
				final double[][] posterior = Viterbi.posterior(OverSeer.hmm);
				out.println("sample " + samples[s]);
				for (int i = 0; i < states.length; i++) {
					out.println(states[i] + " " + bits(posterior[0][i]) + " " + bits(posterior[1][i]));
				}
			}
			OverSeer.input.killTreeMap();
		}
		out.flush();
	}
}
