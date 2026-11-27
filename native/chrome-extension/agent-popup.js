import {issue, say} from './common.js';
const el = id => document.getElementById(id);
const workspace = el('workspace'), level = el('level'), chat = el('control-chat'), button = el('share');
const [tab] = await chrome.tabs.query({active:true,currentWindow:true});
const supported = tab && !tab.incognito && /^https?:\/\//.test(tab.url || '');
el('tab-origin').textContent = supported ? new URL(tab.url).origin : '';
let targets, bridge, busy = false, errorText = '';
el('agent-heading').textContent = say('Agent access','智能体访问');
el('workspace-label').textContent = say('Project / worktree','项目 / 工作树');
el('level-label').textContent = say('Access','权限');
el('chat-label').textContent = say('Conversation','会话');
level.add(new Option(say('Read · worktree agents','读取 · 工作树智能体'),'read'));
level.add(new Option(say('Control · one conversation','控制 · 单个会话'),'control'));
function shareIssue(code) {
  if (code === 'unsupported') return say('Update the ThreadTerm browser host to use agent sharing.','请更新 ThreadTerm 浏览器连接程序以使用智能体共享。');
  if (['host_missing','runtime_offline','handshake','contract','configuration'].includes(code)) return issue(code);
  if (code === 'message_size') return say('The list of sharing targets exceeds the browser host limit.','可共享目标列表超过浏览器连接程序限制。');
  return say('Chrome could not share this tab. Check the debugger banner and reopen the popup to refresh the workspace.',
    'Chrome 无法共享此标签页。请检查调试提示并重新打开弹窗以刷新工作区。');
}
async function request(type, fields={}) {
  const response = await chrome.runtime.sendMessage({type,...fields});
  if (!response?.ok) throw Error(response?.code || 'runtime_offline');
  return response.result;
}
function sessions() {
  const current = targets?.find(w => w.id === workspace.value);
  chat.replaceChildren(...(current?.sessions || []).map(row => new Option(row.title || row.id,row.id)));
}
function render() {
  const control = level.value === 'control', list = el('shares');
  const shared = bridge?.shares.some(r => r.tabId === tab?.id);
  el('control-field').hidden = !control;
  el('grant-fields').hidden = !!shared;
  button.textContent = control ? say('Allow control of this tab','允许控制此标签页') : say('Share this tab for reading','允许读取此标签页');
  button.disabled = busy || !supported || bridge?.status !== 'ready' || !workspace.value || control && !chat.value;
  list.replaceChildren();
  for (const row of bridge?.shares || []) {
    const item = document.createElement('li'), title = document.createElement('strong'), detail = document.createElement('p'), stop = document.createElement('button');
    title.textContent = row.title || row.origin;
    detail.textContent = [row.origin,row.project,row.root || row.workspace,row.level === 'control' ? say('Control','控制')+' · '+row.session : say('Read','读取')].filter(Boolean).join(' · ');
    stop.textContent = say('Stop sharing','停止共享');
    stop.setAttribute('aria-label',stop.textContent+' · '+title.textContent);
    stop.onclick = () => act('agent.stop',{id:row.id});
    item.append(title,detail,stop); list.append(item);
  }
  const status = el('agent-status');
  status.textContent = errorText || (busy ? say('Updating access…','正在更新权限…') :
    bridge?.status !== 'ready' ? bridge?.status && bridge.status !== 'connecting' ? shareIssue(bridge.status) : say('Connecting…','正在连接…') :
    !supported ? say('Open an HTTP or HTTPS tab to share it.','请打开 HTTP 或 HTTPS 标签页。') :
    !workspace.value ? say('Save a project workspace in ThreadTerm to share this tab.','请先在 ThreadTerm 中保存项目工作区。') :
    control && !chat.value && !shared ? say('Open a chat in this worktree to allow control.','请先在此工作树中打开会话。') : '');
}
let latestRefresh = 0;
async function refresh() {
  const version = ++latestRefresh;
  const next = await request('agent.state');
  if (version !== latestRefresh) return;
  bridge = next;
  if (bridge.status === 'ready' && !targets) {
    const metadata = await request('agent.targets');
    if (version !== latestRefresh) return;
    targets = metadata;
    workspace.replaceChildren(...targets.map(w => new Option([w.project,w.name,w.root].filter(Boolean).join(' · '),w.id)));
    sessions();
  }
  if (bridge.status !== 'ready') { targets = undefined; workspace.replaceChildren(); chat.replaceChildren(); }
  render();
}
function refreshStatus() {
  refresh().catch(error => {errorText = shareIssue(error.message); render();});
}
async function act(type, fields) {
  busy = true; errorText = ''; render();
  try { bridge = await request(type,fields); }
  catch (error) { errorText = shareIssue(error.message); }
  finally { busy = false; render(); }
}
button.onclick = () => act('agent.share',{tabId:tab.id,url:tab.url,workspaceId:workspace.value,
  revision:targets.find(w => w.id === workspace.value).revision,level:level.value,sessionId:chat.value});
workspace.onchange = () => { sessions(); render(); };
level.onchange = chat.onchange = render;
chrome.runtime.onMessage.addListener(message => { if (message.type === 'agent.changed') refreshStatus(); });
refreshStatus();
