import { CodeEditor } from './CodeEditor';
import { SurfaceDialog } from './SurfaceDialog';
import type { NavigationLocation } from '../editorNavigation';
import './navigation-library-viewer.css';

export function NavigationLibraryViewer({ document, target, zh, onClose }: { document: { path: string; content: string; readOnly: true }; target: NavigationLocation; zh: boolean; onClose: () => void }) {
  return <SurfaceDialog title={document.path} subtitle={zh ? '只读库文件' : 'Read-only library file'} onClose={onClose} size="wide" className="navigation-library-viewer" footer={<button className="btn" onClick={onClose}>{zh ? '返回' : 'Back'}</button>}>
    <div className="navigation-library-code"><CodeEditor path={document.path} value={document.content} readOnly onChange={() => {}} onSave={() => {}} reveal={{ path: document.path, line: target.line, column: target.column, key: target.targetId ?? target.path }} /></div>
  </SurfaceDialog>;
}
