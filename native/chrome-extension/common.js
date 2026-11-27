export const zh = chrome.i18n.getUILanguage().toLowerCase().startsWith('zh');
export const say = (english, chinese) => zh ? chinese : english;
const messages = {
  host_missing:['Install the ThreadTerm browser host first.','请先安装 ThreadTerm 浏览器连接程序。'],
  runtime_offline:['Open ThreadTerm and try again.','请打开 ThreadTerm 后重试。'],
  handshake:['Could not verify ThreadTerm. Check the host settings.','无法验证 ThreadTerm，请检查连接设置。'],
  contract:['ThreadTerm and the browser host need matching versions.','ThreadTerm 和浏览器连接程序的版本不一致。'],
  forbidden:['Chrome pages, the Web Store and PDFs cannot be picked. For local HTML, allow file access in extension settings.','无法在 Chrome 内置页、应用商店或 PDF 中选取内容。本地 HTML 需在扩展设置中允许访问文件网址。'],
  changed:['The tab or page changed. Pick again.','标签页或页面已更改，请重新选取。'],
  session_gone:['That chat is no longer available. Choose another chat.','该会话已不可用，请选择其他会话。'],
  no_sessions:['Create a chat in ThreadTerm first.','请先在 ThreadTerm 中创建聊天会话。'],
  rejected:['Could not add this comment. Check the selection and try again.','无法添加评论，请检查选区后重试。'],
  configuration:['Check the browser host settings.','请检查浏览器连接设置。'],
  message_size:['This selection is too large. Pick a smaller area.','选区过大，请选择较小的区域。'],
};
export const issue = code => say(...(messages[code] || messages.rejected));
export async function native(command, fields={}) {
  let response;
  try {response=await chrome.runtime.sendNativeMessage('com.threadterm.page_comments',{...fields,command});}
  catch (error) {throw new Error(/not found|not registered|forbidden/i.test(error.message)?'host_missing':'handshake');}
  if (!response?.ok) throw new Error(response?.code || 'rejected');
  return response.result;
}
