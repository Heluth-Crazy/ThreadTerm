import './agent-bundle.js';
import {zh, say, issue} from './common.js';
import {crop} from './crop.js';

chrome.runtime.onInstalled.addListener(() => chrome.contextMenus.create({id:'comment',title:say('Comment in ThreadTerm','在 ThreadTerm 中评论'),contexts:['all']}));
chrome.contextMenus.onClicked.addListener(info => {if (info.menuItemId==='comment') void chrome.action.openPopup();});
const read = async key => (await chrome.storage.session.get(key))[key];
const active = async windowId => (await chrome.tabs.query({active:true,windowId}))[0]?.id;
const key = tabId => 'pick:'+tabId;
const extension = chrome.runtime.getURL('');
const report = async code => {
  await chrome.storage.session.set({lastIssue:code});
  await chrome.action.setBadgeText({text:'!'});
  await chrome.action.setTitle({title:issue(code)});
};

async function start(message) {
  const tab = await chrome.tabs.get(message.tabId);
  if (!tab.active || !/^(?:https?|file):/.test(tab.url || '') || !message.sessionId) throw new Error('forbidden');
  let documentId;
  try {
    [{documentId}] = await chrome.scripting.executeScript({target:{tabId:tab.id},files:['picker.js']});
  } catch {throw new Error('forbidden');}
  const token=crypto.randomUUID();
  await chrome.storage.session.set({[key(tab.id)]:{token,documentId,sessionId:message.sessionId,title:message.title}});
  if (!await chrome.tabs.sendMessage(tab.id,{type:'pick',token,zh},{documentId})) throw new Error('forbidden');
  return true;
}

async function capture(message,sender) {
  const tab=sender.tab, job=await read(key(tab.id));
  if (!job || sender.frameId!==0 || sender.documentId!==job.documentId || job.token!==message.token) throw new Error('changed');
  const {pick,viewport}=message;
  if (!pick || pick.url!==sender.url || !Array.isArray(viewport) || viewport[0]!==pick.url ||
      pick.viewport.width!==viewport[1] || pick.viewport.height!==viewport[2] || viewport[8]!==1) throw new Error('changed');
  let changed=false;
  const activated=info=>{if(info.windowId===tab.windowId) changed=true;};
  const updated=(id,info)=>{if(id===tab.id && (info.status==='loading' || info.url)) changed=true;};
  chrome.tabs.onActivated.addListener(activated);
  chrome.tabs.onUpdated.addListener(updated);
  const verify=async()=>{
    const view=await chrome.tabs.sendMessage(tab.id,{type:'view'},{documentId:job.documentId}).catch(()=>null);
    if (changed || JSON.stringify(view)!==JSON.stringify(viewport) || await active(tab.windowId)!==tab.id) throw new Error('changed');
  };
  let png;
  try {
    await verify();
    const frame=await chrome.tabs.captureVisibleTab(tab.windowId,{format:'png'});
    await verify();
    png=await crop(frame,pick);
  } finally {chrome.tabs.onActivated.removeListener(activated);chrome.tabs.onUpdated.removeListener(updated);}
  const id=crypto.randomUUID(), reviewKey='review:'+id;
  await chrome.storage.session.set({[reviewKey]:{id,pick,png,sessionId:job.sessionId,title:job.title,styles:message.styles,tabId:tab.id,documentId:job.documentId,token:job.token}});
  try {
    const win=await chrome.windows.create({url:'review.html#'+id,type:'popup',width:460,height:570});
    await chrome.storage.session.set({['window:'+win.id]:reviewKey});
  } catch (error) {await chrome.storage.session.remove(reviewKey); throw error;}
}
chrome.windows.onRemoved.addListener(async id=>{
  const name='window:'+id, review=await read(name);
  if(review) await chrome.storage.session.remove([name,review]);
});
chrome.tabs.onRemoved.addListener(tabId=>chrome.storage.session.remove(key(tabId)));
chrome.runtime.onMessage.addListener((message,sender,reply)=>{
  const action=message.type==='start' && sender.url===extension+'popup.html' ? start(message)
    : message.type==='picked' && sender.tab ? capture(message,sender) : undefined;
  if (!action) return;
  action.then(()=>reply({ok:true}),async error=>{await report(error.message);reply({ok:false,code:error.message});});
  return true;
});
