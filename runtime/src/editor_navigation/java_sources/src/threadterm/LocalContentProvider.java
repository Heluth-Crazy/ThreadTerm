package threadterm;

import java.net.URI;
import org.eclipse.core.runtime.IProgressMonitor;
import org.eclipse.jdt.core.IBuffer;
import org.eclipse.jdt.core.IClassFile;
import org.eclipse.jdt.ls.core.internal.DecompilerResult;
import org.eclipse.jdt.ls.core.internal.IDecompiler;
import org.eclipse.jdt.ls.core.internal.JDTUtils;
import org.eclipse.jdt.ls.core.internal.decompiler.FernFlowerDecompiler;

/** Existing attachments first, local bytecode second. Never discover/download sources. */
public final class LocalContentProvider implements IDecompiler {
  private final FernFlowerDecompiler fern = new FernFlowerDecompiler();
  private static DecompilerResult empty() { return new DecompilerResult(""); }

  @Override public DecompilerResult getDecompiledSource(IClassFile file, IProgressMonitor monitor) {
    if (file == null || monitor.isCanceled()) return empty();
    try {
      IBuffer buffer = file.getBuffer();
      if (buffer != null) {
        String content = buffer.getContents();
        return content == null || monitor.isCanceled() ? empty() : new DecompilerResult(content);
      }
      DecompilerResult result = fern.getDecompiledSource(file, monitor);
      return result == null || result.getContent() == null || monitor.isCanceled() ? empty() : result;
    } catch (Exception failure) {
      // An empty non-null result prevents fallback into JDT's network provider.
      return empty();
    }
  }

  @Override public String getSource(IClassFile file, IProgressMonitor monitor) {
    return getDecompiledSource(file, monitor).getContent();
  }

  @Override public String getContent(URI uri, IProgressMonitor monitor) {
    if (uri == null || monitor.isCanceled()) return "";
    try {
      return getSource(JDTUtils.resolveClassFile(uri), monitor);
    } catch (Exception failure) {
      return "";
    }
  }
}
