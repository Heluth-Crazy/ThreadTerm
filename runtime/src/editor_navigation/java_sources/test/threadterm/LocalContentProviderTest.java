package threadterm;

import java.lang.reflect.Proxy;
import org.eclipse.core.runtime.NullProgressMonitor;
import org.eclipse.jdt.core.IBuffer;
import org.eclipse.jdt.core.IClassFile;

/** Run on the pinned JRE with the pinned JDT jars; no workspace or network. */
public final class LocalContentProviderTest {
  private static void check(boolean ok) { if (!ok) throw new AssertionError("local content contract"); }
  private static IClassFile file(IBuffer buffer, boolean fail) {
    return (IClassFile) Proxy.newProxyInstance(IClassFile.class.getClassLoader(), new Class<?>[]{IClassFile.class}, (proxy, method, args) -> {
      if (method.getName().equals("getBuffer")) { if (fail) throw new IllegalStateException("fixture"); return buffer; }
      if (method.getName().equals("getHandleIdentifier")) return "fixed-fixture";
      if (method.getName().equals("getBytes")) throw new IllegalStateException("missing bytecode fixture");
      return null;
    });
  }
  private static IBuffer buffer(String text) {
    return (IBuffer) Proxy.newProxyInstance(IBuffer.class.getClassLoader(), new Class<?>[]{IBuffer.class}, (proxy, method, args) -> method.getName().equals("getContents") ? text : null);
  }
  public static void main(String[] args) {
    LocalContentProvider provider = new LocalContentProvider();
    NullProgressMonitor monitor = new NullProgressMonitor();
    String attached = "/** existing attachment marker */ class Attached {}";
    check(provider.getSource(file(buffer(attached), false), monitor).equals(attached));
    check(provider.getDecompiledSource(file(buffer(attached), false), monitor).getContent().equals(attached));
    check(provider.getDecompiledSource(file(buffer(null), false), monitor).getContent().equals(""));
    check(provider.getDecompiledSource(file(null, true), monitor).getContent().equals(""));
    check(provider.getDecompiledSource(file(null, false), monitor).getContent() != null);
    check(provider.getDecompiledSource(null, monitor).getContent().equals(""));
    check(provider.getContent(null, monitor).equals(""));
    monitor.setCanceled(true);
    check(provider.getDecompiledSource(file(buffer(attached), false), monitor).getContent().equals(""));
    System.out.println("LocalContentProvider: attached source, null/error fallback, cancellation PASS");
  }
}
