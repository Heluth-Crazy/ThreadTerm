import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.MessageDigest;

/** Fixed helper for the DSE compatibility probe. It never accepts source text. */
public final class ThreadTermReadability {
  private static final int MAX_BYTES = 1024 * 1024;

  public static void main(String[] args) throws Exception {
    if (args.length != 1) System.exit(2);
    Path path = Paths.get(args[0]);
    MessageDigest digest = MessageDigest.getInstance("SHA-256");
    byte[] buffer = new byte[32768];
    int total = 0;
    try (InputStream input = Files.newInputStream(path)) {
      for (int count; (count = input.read(buffer)) != -1;) {
        total += count;
        if (total > MAX_BYTES) System.exit(3);
        digest.update(buffer, 0, count);
      }
    }
    byte[] bytes = digest.digest();
    StringBuilder output = new StringBuilder(64);
    for (byte value : bytes) output.append(String.format("%02x", value & 0xff));
    System.out.print(output);
  }
}
