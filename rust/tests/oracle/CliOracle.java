package rohmmcli.rohmm;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;

/**
 * Parses one argument list per input line (arguments separated by U+001F) with
 * the original option definitions and prints what was recognised.
 */
public class CliOracle {
	static final String[] OPTS = { "hmm", "V", "G", "O", "C", "AF", "DefaultMAF", "help", "split", "D", "F", "S", "GT",
			"ER", "AD", "DT", "SN", "SL", "MRL", "MSC", "IncludeUnknowns", "SZ", "Q", "LL" };

	public static void main(String[] args) throws Exception {
		final PrintStream out = new PrintStream(System.out, true, "UTF-8");
		final BufferedReader in = new BufferedReader(new InputStreamReader(System.in, "UTF-8"));
		// Keeps parse errors from printing the usage text and exiting.
		OverSeer.isGUI = true;
		System.setErr(new PrintStream(new java.io.ByteArrayOutputStream()));
		String line;
		while ((line = in.readLine()) != null) {
			OverSeer.cmd = null;
			String result;
			try {
				OverSeer.parseCommands(line.split("\u001f", -1));
				if (OverSeer.cmd == null) {
					result = "ERR";
				} else {
					final StringBuilder b = new StringBuilder("OK");
					for (final String o : OPTS) {
						if (OverSeer.cmd.hasOption(o)) {
							b.append('\t').append(o).append('=').append(String.valueOf(OverSeer.cmd.getOptionValue(o)));
						}
					}
					result = b.toString();
				}
			} catch (final Exception e) {
				result = "ERR";
			}
			out.println(result);
		}
	}
}
