import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react';
import type { RequestResult } from '@threadterm/protocol';
import { request } from '../bridge';
import { navigationError, type NavigationLocation } from '../editorNavigation';
import { SurfaceDialog } from './SurfaceDialog';
import { showContextMenu } from './ContextMenu';
import { SettingsSwitch } from './SettingsControls';
import { Select } from './ui/Select';
import { WbIcon } from '../workbench/icons';
import './editor-navigation.css';

export function EditorNavigationChooser({ title, targets, truncated, zh, onClose, onSelect }: { title: string; targets: NavigationLocation[]; truncated: boolean; zh: boolean; onClose: () => void; onSelect: (value: NavigationLocation) => void }) {
  const [query, setQuery] = useState(''), [selected, setSelected] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const filtered = targets.filter(target => `${target.name ?? ''} ${target.path}`.toLocaleLowerCase().includes(query.toLocaleLowerCase()));
  useEffect(() => { list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }); }, [selected]);
  return <SurfaceDialog title={title} onClose={onClose} size="sm" className="editor-navigation-dialog">
    <input className="editor-navigation-search" autoFocus aria-label={zh ? '筛选符号或路径' : 'Filter symbols or paths'} placeholder={zh ? '筛选符号或路径' : 'Filter symbols or paths'} value={query} onChange={event => { setQuery(event.target.value); setSelected(0); }} role="combobox" aria-expanded="true" aria-controls="editor-navigation-targets" aria-activedescendant={filtered.length ? `editor-navigation-target-${selected}` : undefined} onKeyDown={event => {
      if (event.nativeEvent.isComposing || event.keyCode === 229) return;
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose(); return; }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); setSelected(index => filtered.length ? (index + (event.key === 'ArrowDown' ? 1 : filtered.length - 1)) % filtered.length : 0); }
      if (event.key === 'Enter' && filtered[selected]) { event.preventDefault(); onSelect(filtered[selected]); }
    }} />
    <div ref={list} className="editor-navigation-targets" id="editor-navigation-targets" role="listbox" aria-label={title}>
      {filtered.map((target, index) => <button type="button" tabIndex={-1} role="option" aria-selected={index === selected} id={`editor-navigation-target-${index}`} key={`${target.path}:${target.line}:${target.column}:${index}`} onMouseMove={() => setSelected(index)} onClick={() => onSelect(target)}><strong>{target.name ?? target.path.split(/[\\/]/).at(-1)}</strong><small>{target.path}:{target.line}:{target.column}</small></button>)}
      {!filtered.length && <p>{zh ? '没有匹配项。' : 'No matches.'}</p>}
    </div>
    {truncated && <p className="note">{zh ? '结果过多，仅显示前一部分。' : 'Only the first results are shown.'}</p>}
  </SurfaceDialog>;
}

type Configuration = RequestResult<'editorNavigation.configuration'>;
type ManagedTool = 'rust' | 'java';
type InstallerStatus = RequestResult<'editorNavigation.installStatus'>;
const languages: ReadonlyArray<{ id: 'typescript' | 'python' | 'rust' | 'java'; label: string; managed?: ManagedTool }> = [
  { id: 'typescript', label: 'TypeScript / JavaScript' },
  { id: 'python', label: 'Python' },
  { id: 'rust', label: 'Rust', managed: 'rust' as const },
  { id: 'java', label: 'Java', managed: 'java' as const },
] as const;
const advancedTools = { typescript: 'TypeScript / JavaScript', rust: 'Rust', python: 'Python', java: 'Java', jdtls: 'Java language server' };
const toolPicker = () => (window.threadterm as typeof window.threadterm & { chooseLanguageToolArchives?: (tool: ManagedTool) => Promise<string[] | null> }).chooseLanguageToolArchives;
const sourceLabel = (source: string | undefined, zh: boolean) => source === 'Built-in' ? (zh ? '随应用提供' : 'Built in') : source === 'ThreadTerm' ? 'ThreadTerm' : source === 'VS Code' ? 'VS Code' : source === 'System' ? (zh ? '系统已安装' : 'System') : source === 'Custom' ? (zh ? '自选位置' : 'Custom') : undefined;
export function EditorNavigationSettings({ zh, onClose, onChanged, projectId, worktreePath }: { zh: boolean; onClose: () => void; onChanged: () => void; projectId?: string; worktreePath?: string }) {
  const [value, setValue] = useState<Configuration>(), [error, setError] = useState<string>(), [saving, setSaving] = useState(false), [advanced, setAdvanced] = useState(false);
  const [installs, setInstalls] = useState<Partial<Record<ManagedTool, InstallerStatus>>>({});
  const [removing, setRemoving] = useState<ManagedTool>();
  const [projectPolicy, setProjectPolicy] = useState<RequestResult<'editorNavigation.projectPolicy'>>();
  const mounted = useRef(true);
  const load = async (preserveEdits = false) => {
    setError(undefined);
    try { const next = await request('editorNavigation.configuration', {}); if (mounted.current) setValue(current => preserveEdits && current ? { ...next, enabled: current.enabled, tools: current.tools } : next); }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
  };
  useEffect(() => { mounted.current = true; void load(); return () => { mounted.current = false; }; }, []);
  useEffect(() => {
    if (saving || !value?.detected.some(tool => tool.message === 'Compatibility check is running')) return;
    const timer = setTimeout(() => void load(true), 300);
    return () => clearTimeout(timer);
  }, [value, saving]);
  useEffect(() => { if (!projectId) return; void request('editorNavigation.projectPolicy', { projectId, worktreePath }).then(policy => { if (mounted.current) setProjectPolicy(policy); }).catch(() => {}); }, [projectId, worktreePath]);
  const save = async () => {
    if (!value) return;
    setSaving(true); setError(undefined);
    try { const next = await request('editorNavigation.configure', { enabled: value.enabled, tools: value.tools }); if (mounted.current) { setValue(next); onChanged(); } }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
    finally { if (mounted.current) setSaving(false); }
  };
  const refreshInstall = async (tool: ManagedTool) => {
    const status = await request('editorNavigation.installStatus', { tool });
    if (mounted.current) setInstalls(current => ({ ...current, [tool]: status }));
    return status;
  };
  const install = async (tool: ManagedTool, archivePaths?: string[]) => {
    setError(undefined);
    try {
      let status = await request('editorNavigation.install', archivePaths?.length ? { tool, archivePaths } : { tool });
      if (mounted.current) setInstalls(current => ({ ...current, [tool]: status }));
      while (mounted.current && (status.state === 'downloading' || status.state === 'installing')) {
        await new Promise(resolve => setTimeout(resolve, 300));
        status = await refreshInstall(tool);
      }
      if (status.state === 'ready') { await load(); onChanged(); }
      if (status.state === 'failed') setError(status.message ?? (zh ? '安装没有完成。' : 'Installation did not finish.'));
    } catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
  };
  const installFromFile = async (tool: ManagedTool) => {
    const pick = toolPicker();
    if (!pick) { setError(zh ? '此版本无法选择离线安装包。' : 'This version cannot choose an offline installer.'); return; }
    try { const paths = await pick(tool); if (paths?.length) await install(tool, paths); }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
  };
  const cancelInstall = async (tool: ManagedTool) => {
    try { const status = await request('editorNavigation.cancelInstall', { tool }); if (mounted.current) setInstalls(current => ({ ...current, [tool]: status })); }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
  };
  const remove = async (tool: ManagedTool) => {
    setRemoving(tool); setError(undefined);
    try {
      let status = await request('editorNavigation.removeTool', { tool });
      if (mounted.current) setInstalls(current => ({ ...current, [tool]: status }));
      while (mounted.current && (status.state === 'installing' || status.state === 'downloading')) {
        await new Promise(resolve => setTimeout(resolve, 300)); status = await refreshInstall(tool);
      }
      if (mounted.current) {
        if (status.state === 'failed') { setError(status.message ?? (zh ? '移除没有完成。' : 'Removal did not finish.')); return; }
        await load(true); onChanged();
      }
    }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
    finally { if (mounted.current) setRemoving(undefined); }
  };
  const updateProjectPolicy = async (patch: { gradle?: 'allow' | 'deny'; mavenOnline?: boolean }) => {
    if (!projectId) return;
    try { const next = await request('editorNavigation.setProjectPolicy', { projectId, worktreePath, ...patch }); if (mounted.current) setProjectPolicy(next); }
    catch (failure) { if (mounted.current) setError(navigationError(failure, zh)); }
  };
  // One card per concern, one line per language, as on Settings › Agents (owner 2026-11-14: the reference page):
  // the state sits at the end, at most one primary button (Install, or Cancel while it runs), the rest under ⋯.
  const stateOf = (language: typeof languages[number], current: Configuration) => {
    const tools = language.id === 'java' ? current.detected.filter(tool => tool.id === 'java' || tool.id === 'jdtls') : current.detected.filter(tool => tool.id === language.id);
    const ready = tools.length > 0 && tools.every(tool => tool.available);
    const managed = language.managed, status = managed ? installs[managed] : undefined;
    const busy = status?.state === 'downloading' || status?.state === 'installing';
    const source = tools.map(tool => sourceLabel(tool.source, zh)).find(Boolean), version = tools.map(tool => tool.version).find(Boolean);
    const problem = tools.find(tool => !tool.available && tool.message)?.message;
    const removable = tools.some(tool => tool.source === 'ThreadTerm');
    const percent = status?.total ? Math.round(((status.received ?? 0) / status.total) * 100) : undefined;
    const removingThis = Boolean(managed && removing === managed);
    const kind = removingThis || busy ? 'busy' : status?.state === 'failed' ? 'failed' : ready ? 'ready' : managed ? 'missing' : 'failed';
    const label = { busy: removingThis ? (zh ? '正在移除' : 'Removing') : status?.state === 'downloading' ? (zh ? `正在下载${percent === undefined ? '' : ` ${percent}%`}` : `Downloading${percent === undefined ? '' : ` ${percent}%`}`) : (zh ? '正在安装' : 'Installing'), failed: zh ? '不可用' : 'Unavailable', ready: zh ? '可用' : 'Ready', missing: zh ? '未安装' : 'Not installed' }[kind];
    const detail = status?.state === 'failed' ? status.message : ready ? [source, version].filter(Boolean).join(' · ') : managed ? (problem ?? (zh ? '点击安装，无需自己配置。' : 'Install sets it up for you.')) : problem;
    return { ready, managed, busy, removable, kind, label, detail };
  };
  const openMore = (event: ReactMouseEvent<HTMLButtonElement>, language: typeof languages[number], ready: boolean, removable: boolean) => {
    const anchor = event.currentTarget, box = anchor.getBoundingClientRect(), managed = language.managed;
    showContextMenu({ x: box.right - 220, y: box.bottom + 4, restoreFocus: anchor, items: [
      ...(managed && ready ? [{ id: 'repair', label: zh ? '修复' : 'Repair', onSelect: () => void install(managed) }] : []),
      ...(managed ? [{ id: 'install-file', label: zh ? '从文件安装…' : 'Install from file…', onSelect: () => void installFromFile(managed) }] : []),
      { id: 'custom', label: zh ? '使用自选位置…' : 'Use a custom location…', onSelect: () => setAdvanced(true) },
      ...(managed && removable ? [{ id: 'separator', label: '', separator: true }, { id: 'remove', label: zh ? '移除' : 'Remove', danger: true, onSelect: () => void remove(managed) }] : []),
    ] });
  };
  const readyCount = value ? languages.filter(language => stateOf(language, value).ready).length : 0;
  return <SurfaceDialog title={zh ? '代码跳转' : 'Code navigation'} onClose={onClose} className="editor-navigation-dialog" footer={<><button type="button" className="cg-ghost" onClick={() => void load()} disabled={saving}>{zh ? '重新检测' : 'Detect again'}</button><span className="editor-navigation-footer-gap" /><button className="btn btn-primary" onClick={() => void save()} disabled={!value || saving}>{saving ? (zh ? '正在保存…' : 'Saving…') : (zh ? '保存' : 'Save')}</button></>}>
    {error && <p className="surface-error" role="alert">{error}</p>}
    {!value && !error && <p role="status">{zh ? '正在检测…' : 'Detecting…'}</p>}
    {value && <div className="editor-navigation-settings">
      <section className="editor-navigation-card">
        <div className="editor-navigation-row">
          <div className="editor-navigation-main"><strong>{zh ? '跨文件跳转到定义' : 'Jump to definitions across files'}</strong><small>{zh ? '首次跳转时才启动；工具只在你点击安装后下载，设置只保存在这台电脑。' : 'Starts on your first jump. Tools download only when you click Install, and settings stay on this computer.'}</small></div>
          <SettingsSwitch aria-label={zh ? '启用代码跳转' : 'Enable code navigation'} checked={value.enabled} onChange={enabled => setValue({ ...value, enabled })}>{''}</SettingsSwitch>
        </div>
      </section>
      <section className="editor-navigation-card" aria-label={zh ? '语言' : 'Languages'}>
        <div className="editor-navigation-head"><strong>{zh ? '语言' : 'Languages'}</strong><small>{zh ? `${readyCount} 个可用 · ${languages.length - readyCount} 个需要设置` : `${readyCount} ready · ${languages.length - readyCount} need setup`}</small></div>
        {languages.map(language => {
          const state = stateOf(language, value), managed = state.managed;
          return <div className="editor-navigation-row editor-navigation-tool-row" key={language.id}>
            <div className="editor-navigation-main"><strong>{language.label}</strong>{state.detail && <small>{state.detail}</small>}</div>
            <span className={`editor-navigation-state is-${state.kind}`}>{state.kind === 'busy' ? <span className="editor-navigation-spin" aria-hidden="true" /> : <span className="editor-navigation-dot" aria-hidden="true" />}{state.label}</span>
            {managed && state.busy && removing !== managed && <button type="button" className="cg-ghost" onClick={() => void cancelInstall(managed)}>{zh ? '取消' : 'Cancel'}</button>}
            {managed && !state.busy && !state.ready && <button type="button" className="cg-ghost cg-primary" onClick={() => void install(managed)}>{zh ? '安装' : 'Install'}</button>}
            <button type="button" className="cg-ghost cg-icon" disabled={state.busy} aria-label={zh ? `${language.label} 的更多操作` : `More actions for ${language.label}`} title={zh ? '更多' : 'More'} onClick={event => openMore(event, language, state.ready, state.removable)}><WbIcon name="more" /></button>
          </div>;
        })}
      </section>
      {projectPolicy && (projectPolicy.hasGradle || projectPolicy.hasMaven) && <section className="editor-navigation-card editor-navigation-project-policy" aria-label={zh ? '此项目' : 'This project'}>
        <div className="editor-navigation-head"><strong>{zh ? '此项目' : 'This project'}</strong></div>
        {projectPolicy.hasGradle && <div className="editor-navigation-row">
          <div className="editor-navigation-main"><strong>{zh ? '导入 Gradle 项目' : 'Import the Gradle project'}</strong><small>{zh ? '导入会运行项目自己的 Gradle 构建。' : "Importing runs the project's own Gradle build."}</small></div>
          <Select className="btn-sm" aria-label={zh ? '导入 Gradle 项目' : 'Import the Gradle project'} value={projectPolicy.gradle} onChange={event => { const gradle = event.target.value; if (gradle === 'allow' || gradle === 'deny') void updateProjectPolicy({ gradle }); }}>
            {projectPolicy.gradle === 'ask' && <option value="ask">{zh ? '跳转时询问' : 'Ask first'}</option>}
            <option value="allow">{zh ? '允许' : 'Allow'}</option>
            <option value="deny">{zh ? '不导入' : "Don't import"}</option>
          </Select>
        </div>}
        {projectPolicy.hasMaven && <div className="editor-navigation-row">
          <div className="editor-navigation-main"><strong>{zh ? '下载缺少的 Maven 依赖' : 'Download missing Maven dependencies'}</strong><small>{zh ? '关闭时只使用本机缓存。' : 'When off, only the local cache is used.'}</small></div>
          <SettingsSwitch aria-label={zh ? '允许 Maven 下载依赖' : 'Allow Maven downloads'} checked={projectPolicy.mavenOnline} onChange={mavenOnline => void updateProjectPolicy({ mavenOnline })}>{''}</SettingsSwitch>
        </div>}
      </section>}
      <section className="editor-navigation-card">
        <button className="editor-navigation-row editor-navigation-disclosure" type="button" aria-expanded={advanced} onClick={() => setAdvanced(open => !open)}>
          <span className="editor-navigation-main"><strong>{zh ? '自选工具位置' : 'Custom tool locations'}</strong><small>{zh ? '留空时依次使用 ThreadTerm、应用自带和系统中的工具。' : 'Leave empty to use ThreadTerm, built-in, then system tools.'}</small></span>
          <WbIcon name="chevron-right" />
        </button>
        {advanced && <div className="editor-navigation-advanced-fields">{(Object.keys(advancedTools) as Array<keyof typeof advancedTools>).map(id => <label key={id}><span>{advancedTools[id]}</span><input type="text" value={value.tools[id] ?? ''} placeholder={id === 'jdtls' ? (zh ? '服务文件夹' : 'Service folder') : (zh ? '选择已有程序的位置' : 'Choose an existing program location')} onChange={event => setValue({ ...value, tools: { ...value.tools, [id]: event.target.value } })} /></label>)}</div>}
      </section>
      <p className="editor-navigation-note">{zh ? 'Java 项目会先用本机缓存，运行 Gradle 构建前会先问你。如果文件保护软件拦截了某个工具，ThreadTerm 会告诉你需要放行哪个程序。' : 'Java uses local caches first and asks before running a Gradle build. If file protection software blocks a tool, ThreadTerm names the program to allow.'}</p>
    </div>}
  </SurfaceDialog>;
}
