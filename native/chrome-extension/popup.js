import {say,zh,issue,native} from './common.js';
document.documentElement.lang=zh?'zh-CN':'en';
const byId=id=>document.getElementById(id), sessions=byId('sessions'), pick=byId('pick'), status=byId('status');
byId('label').textContent=say('Destination chat','目标会话');
byId('hint').textContent=say('Click an element or drag an area. Review the crop before adding your note.','点击元素或拖选区域。确认截图后再添加评论。');
pick.textContent=say('Pick on this page','在页面上选取');
status.textContent=say('Connecting…','正在连接…');
try {
  const {sessions:rows}=await native('listSessions');
  if (!rows.length) throw new Error('no_sessions');
  for (const row of rows) sessions.add(new Option(row.title||row.id,row.id));
  const {lastSession}=await chrome.storage.local.get('lastSession');
  if (rows.some(row=>row.id===lastSession)) sessions.value=lastSession;
  const {lastIssue}=await chrome.storage.session.get('lastIssue');
  status.textContent=lastIssue?issue(lastIssue):'';
  await chrome.storage.session.remove('lastIssue');
  await chrome.action.setBadgeText({text:''});
  sessions.disabled=pick.disabled=false;
} catch(error) {status.textContent=issue(error.message);}
sessions.onchange=()=>chrome.storage.local.set({lastSession:sessions.value});
pick.onclick=async()=>{
  pick.disabled=true;
  try {
    const [tab]=await chrome.tabs.query({active:true,currentWindow:true});
    await chrome.storage.local.set({lastSession:sessions.value});
    const response=await chrome.runtime.sendMessage({type:'start',tabId:tab.id,sessionId:sessions.value,title:sessions.selectedOptions[0].text});
    if (!response.ok) throw new Error(response.code);
    window.close();
  } catch(error) {status.textContent=issue(error.message);pick.disabled=false;}
};
