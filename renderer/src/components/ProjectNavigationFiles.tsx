import { useEffect, useRef, useState } from 'react';
import type { PaneLayout } from '@threadterm/protocol';
import { CodeEditor } from './CodeEditor';
import { FileWorkspace } from './FileWorkspace';
import { useTranslation } from '../i18n';
import { Icon } from './PrototypeIcon';
import { WorkspaceTabBar, type EphemeralLibraryTab } from './WorkspaceTabBar';
import './workspace-parity.css';

const SOURCE_TAB_ID = 'project-files-source';
const PANE_ID = 'project-files';
const MAX_LIBRARY_TABS = 20;
const MAX_LIBRARY_BYTES = 8 * 1024 * 1024;
type LibraryTab = EphemeralLibraryTab & { revealKey: string; focusKey: string };

export type ProjectNavigationFilesProps = {
  projectId: string;
  worktreePath?: string;
  rootPath: string;
  initialPath?: string;
  initialStaged?: boolean;
  initialView: 'file' | 'diff';
  onBack: () => void;
};

/**
 * Project Files owns only the temporary read-only targets opened by editor
 * navigation. The editable FileWorkspace remains mounted, so changing between
 * a library target and the source does not discard its draft, selection, or
 * CodeMirror undo history.
 */
export function ProjectNavigationFiles({ projectId, worktreePath, rootPath, initialPath, initialStaged, initialView, onBack }: ProjectNavigationFilesProps) {
  const { locale } = useTranslation();
  const zh = locale === 'zh-CN';
  const [libraryTabs, setLibraryTabs] = useState<LibraryTab[]>([]);
  const [activeId, setActiveId] = useState(SOURCE_TAB_ID);
  const [sourceFocusKey, setSourceFocusKey] = useState('');
  const libraryTabsRef = useRef(libraryTabs);
  const publish = (tabs: LibraryTab[], active: string) => {
    libraryTabsRef.current = tabs;
    setLibraryTabs(tabs);
    setActiveId(active);
  };

  // State is component-local. A scope remount clears it immediately; this
  // cleanup also makes the lifetime explicit when the Project Files view exits.
  useEffect(() => () => {
    libraryTabsRef.current = [];
  }, []);
  useEffect(() => {
    setActiveId(SOURCE_TAB_ID);
    setSourceFocusKey(crypto.randomUUID());
  }, [initialView, initialPath]);

  const openLibrary = (document: { path: string; content: string; readOnly: true }, target: { line: number; column: number }) => {
    let tabs = [...libraryTabsRef.current];
    const existing = tabs.findIndex(tab => tab.path === document.path && tab.content === document.content);
    let selected: string;
    if (existing >= 0) {
      tabs[existing] = { ...tabs[existing]!, line: target.line, column: target.column, revealKey: crypto.randomUUID() };
      selected = tabs[existing]!.id;
    } else {
      const candidate: LibraryTab = { id: crypto.randomUUID(), kind: 'library', ...document, line: target.line, column: target.column, revealKey: crypto.randomUUID(), focusKey: crypto.randomUUID() };
      let bytes = tabs.reduce((size, tab) => size + new TextEncoder().encode(tab.content).byteLength, 0);
      while (tabs.length >= MAX_LIBRARY_TABS || bytes + new TextEncoder().encode(candidate.content).byteLength > MAX_LIBRARY_BYTES) {
        const evicted = tabs.shift();
        if (!evicted) break;
        bytes -= new TextEncoder().encode(evicted.content).byteLength;
      }
      tabs = [...tabs, candidate];
      selected = candidate.id;
    }
    publish(tabs, selected);
  };

  const sourceTab = { id: SOURCE_TAB_ID, kind: 'file' as const, projectId, worktreePath, path: rootPath };
  const layout: PaneLayout = { kind: 'pane', id: PANE_ID, tabs: [sourceTab], activeTabId: SOURCE_TAB_ID };
  const active = activeId === SOURCE_TAB_ID || libraryTabs.some(tab => tab.id === activeId) ? activeId : SOURCE_TAB_ID;
  const closeLibrary = (tabId: string, mode: 'current' | 'others' | 'all') => {
    if (tabId === SOURCE_TAB_ID) {
      if (mode === 'others') publish([], SOURCE_TAB_ID);
      else onBack();
      return;
    }
    if (mode === 'all') {
      onBack();
      return;
    }
    const tabs = mode === 'current'
      ? libraryTabsRef.current.filter(tab => tab.id !== tabId)
      : mode === 'others'
        ? libraryTabsRef.current.filter(tab => tab.id === tabId)
        : [];
    if (mode === 'current') setSourceFocusKey(crypto.randomUUID());
    publish(tabs, mode === 'others' ? tabId : SOURCE_TAB_ID);
  };
  const activateTab = (tabId: string) => {
    if (tabId === SOURCE_TAB_ID) {
      setActiveId(SOURCE_TAB_ID);
      setSourceFocusKey(crypto.randomUUID());
      return;
    }
    const tabs = libraryTabsRef.current.map(tab => tab.id === tabId ? { ...tab, focusKey: crypto.randomUUID() } : tab);
    publish(tabs, tabId);
  };

  return <section className="workspace-pane ws-pane project-navigation-files" style={{ flex: '1 1 auto', minHeight: 0 }}>
    <WorkspaceTabBar
      layout={layout}
      sessions={[]}
      ephemeralTabs={libraryTabs}
      active={{ paneId: PANE_ID, tabId: active }}
      paneLabel={zh ? '项目文件' : 'Project files'}
      onActivate={target => activateTab(target.tabId)}
      onClose={(target, mode) => closeLibrary(target.tabId, mode)}
      onReorder={() => {}}
      presentation={new Map([[SOURCE_TAB_ID, { label: zh ? '文件' : 'Files', title: rootPath }]])}
    >
      {active !== SOURCE_TAB_ID && <span className="ws-chip"><Icon name="file"/>{zh ? '只读' : 'Read-only'}</span>}
    </WorkspaceTabBar>
    <div className="pane-card">
      <div className="pane-body">
      <div className="pane-tab-surface" data-content-id={SOURCE_TAB_ID} id={`workspace-panel-${PANE_ID}-${SOURCE_TAB_ID}`} role="tabpanel" aria-labelledby={`workspace-tab-${PANE_ID}-${SOURCE_TAB_ID}`} hidden={active !== SOURCE_TAB_ID} inert={active !== SOURCE_TAB_ID}>
        <FileWorkspace
          projectId={projectId}
          worktreePath={worktreePath}
          initialView={initialView}
          initialPath={initialPath}
          initialStaged={initialStaged}
          rootPath={rootPath}
          active={active === SOURCE_TAB_ID}
          focusKey={sourceFocusKey}
          onOpenLibrary={openLibrary}
        />
      </div>
      {libraryTabs.map(tab => <div key={tab.id} className="pane-tab-surface" data-content-id={tab.id} id={`workspace-panel-${PANE_ID}-${tab.id}`} role="tabpanel" aria-labelledby={`workspace-tab-${PANE_ID}-${tab.id}`} hidden={active !== tab.id} inert={active !== tab.id}>
        <CodeEditor path={tab.path} value={tab.content} readOnly onChange={() => {}} onSave={() => {}} reveal={{ path: tab.path, line: tab.line, column: tab.column, key: tab.revealKey }} focusKey={tab.focusKey} />
      </div>)}
      </div>
    </div>
  </section>;
}
