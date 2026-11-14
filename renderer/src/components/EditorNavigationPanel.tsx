import { useEffect, useRef, useState } from 'react';
import type { RequestResult } from '@threadterm/protocol';
import { request } from '../bridge';
import { navigationError, type NavigationLocation } from '../editorNavigation';
import { SurfaceDialog } from './SurfaceDialog';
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
  return <SurfaceDialog title={zh ? '代码跳转' : 'Code navigation'} onClose={onClose} className="editor-navigation-dialog" footer={<><button className="btn" onClick={() => void load()} disabled={saving}>{zh ? '重新检测' : 'Detect again'}</button><button className="btn btn-primary" onClick={() => void save()} disabled={!value || saving}>{zh ? '保存' : 'Save'}</button></>}>
    <p className="note">{zh ? '首次跳转或查看符号时才启动。工具只会在你点击安装后下载，设置只保存在这台电脑。' : 'Code help starts only when you use it. Tools download only after you choose Install, and these settings stay on this computer.'}</p>
    {error && <p role="alert">{error}</p>}
    {!value && !error && <p>{zh ? '正在检测…' : 'Detecting…'}</p>}
    {value && <div className="editor-navigation-settings"><div className="editor-navigation-group"><label className="editor-navigation-toggle"><input type="checkbox" checked={value.enabled} onChange={event => setValue({ ...value, enabled: event.target.checked })} /><span>{zh ? '启用代码跳转' : 'Enable code navigation'}</span></label></div>
      <div className="editor-navigation-group">{languages.map(language => {
        const tools = language.id === 'java' ? value.detected.filter(tool => tool.id === 'java' || tool.id === 'jdtls') : value.detected.filter(tool => tool.id === language.id);
        const ready = tools.length > 0 && tools.every(tool => tool.available);
        const managed = language.managed;
        const status = managed ? installs[managed] : undefined;
        const busy = status?.state === 'downloading' || status?.state === 'installing';
        const details = tools.map(tool => [sourceLabel(tool.source, zh), tool.version, tool.message ?? tool.path].filter(Boolean).join(' · ')).filter(Boolean).join(' / ');
        return <div className="editor-navigation-tool-row" key={language.id}><div><strong>{language.label}</strong><small>{(managed && removing === managed) ? (zh ? '正在移除…' : 'Removing…') : status?.message ?? (busy ? (zh ? '正在准备…' : 'Preparing…') : details || (ready ? (zh ? '可用' : 'Ready') : (zh ? '尚未准备好' : 'Not ready')))}</small>{status?.total !== undefined && <small>{status.received ?? 0} / {status.total}</small>}</div><div className="editor-navigation-tool-actions">{managed && busy && removing !== managed && <button className="btn btn-sm" onClick={() => void cancelInstall(managed)}>{zh ? '取消' : 'Cancel'}</button>}{managed && !busy && !ready && <button className="btn btn-sm btn-primary" onClick={() => void install(managed)}>{zh ? '安装' : 'Install'}</button>}{managed && !busy && ready && <button className="btn btn-sm" onClick={() => void install(managed)}>{zh ? '修复' : 'Repair'}</button>}{managed && !busy && <button className="btn btn-sm" onClick={() => void installFromFile(managed)}>{zh ? '从文件安装…' : 'Install from file…'}</button>}{managed && !busy && tools.some(tool => tool.source === 'ThreadTerm') && <button className="btn btn-sm" onClick={() => void remove(managed)}>{zh ? '移除' : 'Remove'}</button>}</div></div>;
      })}</div>
      <button className="editor-navigation-advanced" type="button" aria-expanded={advanced} onClick={() => setAdvanced(value => !value)}>{advanced ? (zh ? '隐藏高级选项' : 'Hide advanced options') : (zh ? '高级选项' : 'Advanced options')}</button>
      {advanced && <div className="editor-navigation-group editor-navigation-advanced-fields">{(Object.keys(advancedTools) as Array<keyof typeof advancedTools>).map(id => <label key={id}><span>{advancedTools[id]}</span><input type="text" value={value.tools[id] ?? ''} placeholder={id === 'jdtls' ? (zh ? '服务文件夹' : 'Service folder') : (zh ? '选择已有程序的位置' : 'Choose an existing program location')} onChange={event => setValue({ ...value, tools: { ...value.tools, [id]: event.target.value } })} /><small>{zh ? '留空会按顺序使用 ThreadTerm、应用自带和系统中的工具。' : 'Leave empty to use ThreadTerm, built-in, then system tools in order.'}</small></label>)}</div>}
      {projectPolicy && (projectPolicy.hasGradle || projectPolicy.hasMaven) && <div className="editor-navigation-group editor-navigation-project-policy">{projectPolicy.hasGradle && <div className="editor-navigation-tool-row"><div><strong>{zh ? 'Gradle 项目' : 'Gradle project'}</strong><small>{projectPolicy.gradle === 'allow' ? (zh ? '已允许导入' : 'Import allowed') : projectPolicy.gradle === 'deny' ? (zh ? '已拒绝导入' : 'Import declined') : (zh ? '跳转时会先询问' : 'Ask before importing')}</small></div>{projectPolicy.gradle !== 'ask' && <button className="btn btn-sm" onClick={() => void updateProjectPolicy({ gradle: projectPolicy.gradle === 'allow' ? 'deny' : 'allow' })}>{projectPolicy.gradle === 'allow' ? (zh ? '拒绝' : 'Decline') : (zh ? '允许' : 'Allow')}</button>}</div>}{projectPolicy.hasMaven && <label className="editor-navigation-toggle"><input type="checkbox" checked={projectPolicy.mavenOnline} onChange={event => void updateProjectPolicy({ mavenOnline: event.target.checked })} /><span>{zh ? '允许 Maven 下载依赖' : 'Allow Maven downloads'}</span></label>}</div>}
      <p className="note">{zh ? 'Java 项目会先使用本地缓存；运行 Gradle 项目脚本前会询问你。Rust 的生成代码可能无法跳转。' : 'Java uses local caches first and asks before running Gradle project scripts. Rust generated code can be unavailable.'}</p>
      <p className="note">{zh ? '语言服务按自身权限读取项目；文件兼容模式不会授予它们访问权限。' : 'Language services use their own file access permissions; file compatibility mode does not grant them access.'}</p>
    </div>}
  </SurfaceDialog>;
}
