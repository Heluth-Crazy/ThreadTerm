package threadterm;

import org.eclipse.jdt.ls.core.internal.JavaLanguageServerPlugin;
import org.osgi.framework.BundleActivator;
import org.osgi.framework.BundleContext;

public final class Activator implements BundleActivator {
  @Override public void start(BundleContext context) { new LocalContentProvider(); JavaLanguageServerPlugin.logInfo("ThreadTerm local library sources ready"); }
  @Override public void stop(BundleContext context) { }
}
