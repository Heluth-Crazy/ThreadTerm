package threadterm;

import java.util.List;
import org.eclipse.core.runtime.IProgressMonitor;
import org.eclipse.core.runtime.IConfigurationElement;
import org.eclipse.core.runtime.Platform;
import org.eclipse.jdt.ls.core.internal.IDelegateCommandHandler;
import org.eclipse.jdt.ls.core.internal.JavaLanguageServerPlugin;

/** Fixed runtime-owned readiness handshake; accepts no project command or arguments. */
public final class HealthCommand implements IDelegateCommandHandler {
  @Override public Object executeCommand(String command, List<Object> arguments, IProgressMonitor monitor) {
    if (!"threadterm.navigation.localContentReady".equals(command)
        || (arguments != null && !arguments.isEmpty()) || monitor.isCanceled()) return "";
    List<String> expected = List.of("threadtermLocalContentProvider", "sourceContentProvider", "fernflowerContentProvider");
    if (!expected.equals(JavaLanguageServerPlugin.getPreferencesManager().getPreferences().getPreferredContentProviderIds())) return "";
    for (IConfigurationElement element : Platform.getExtensionRegistry().getConfigurationElementsFor("org.eclipse.jdt.ls.core.contentProvider")) {
      if (expected.contains(element.getAttribute("id"))) continue;
      try {
        String priority = element.getAttribute("priority");
        if (priority != null && Integer.parseInt(priority) < 1) return "";
      } catch (NumberFormatException ignored) { /* JDT defaults an invalid priority to 500. */ }
    }
    new LocalContentProvider();
    return "local-content-v1";
  }
}
