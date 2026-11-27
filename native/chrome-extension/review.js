import {say,zh,issue,native} from './common.js';
document.documentElement.lang=zh?'zh-CN':'en';
const find=id=>document.getElementById(id);
const key='review:'+location.hash.slice(1), job=(await chrome.storage.session.get(key))[key];
find('title').textContent=say('Page comment','页面评论');
find('label').textContent=say('Comment','评论');
find('save').textContent=say('Add to draft','添加到草稿');
if(!job) find('status').textContent=issue('changed');
else {
  find('target').textContent=say('To: ','目标：')+job.title;
  find('source').textContent=say('Page: ','页面：')+job.pick.url;
  find('crop').src='data:image/png;base64,'+job.png;
  find('crop').alt=say('Selected area','选区截图');
  if(job.styles && Object.keys(job.styles).length){
    find('inspect').hidden=false;find('stylesLabel').textContent=say('Inspect CSS','查看 CSS');
    find('styles').textContent=Object.entries(job.styles).map(([name,value])=>name+': '+value).join('\n');
  }
  find('save').disabled=false;
  document.querySelector('form').onsubmit=async event=>{
    event.preventDefault();
    if(!find('note').value.trim()) return;
    find('save').disabled=true;
    try {
      await native('addComment',{id:job.id,sessionId:job.sessionId,pick:job.pick,png:job.png,body:find('note').value.trim()});
      await chrome.tabs.sendMessage(job.tabId,{type:'accepted',token:job.token},{documentId:job.documentId}).catch(()=>{});
      await chrome.storage.session.remove(key);
      find('note').disabled=true;
      find('status').textContent=say('Added to the chat draft. Nothing was sent.','已添加到聊天草稿，消息尚未发送。');
    } catch(error){find('status').textContent=issue(error.message);find('save').disabled=false;}
  };
}
