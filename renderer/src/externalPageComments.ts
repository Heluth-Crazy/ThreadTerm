import { isRecord, validateRequest, type PagePick, type ReviewDraft } from '@threadterm/protocol';
import { operationId, request, subscribeEvents } from './bridge';
import { formatReviewComments, type PageComment } from './reviewComments';

async function readExternalShot(id: string): Promise<string> {
  const result = await request('attachment.read', {assetId:id,limit:640*1024});
  if (result.assetId !== id || result.name !== 'page-comment.png' || result.offset !== 0 || !result.eof || result.size <= 0 || result.size > 640*1024 || result.chunk.length !== Math.ceil(result.size/3)*4)
    throw new Error('Invalid page screenshot');
  return 'data:image/png;base64,' + result.chunk;
}

async function unpack(row: ReviewDraft, sessionId: string): Promise<{comment:PageComment;image:string}> {
  const value = row.draft;
  if (!isRecord(value) || value.kind !== 'page' || row.scopeProjectId !== 'chrome-composer' || row.scopeRoot !== sessionId || !isRecord(value.provenance) || value.provenance.sessionId !== sessionId ||
      typeof value.id!=='string' || !/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(value.id) ||
      row.draftId !== 'chrome:'+value.id || !isRecord(value.shot) || value.shot.id !== value.id || typeof value.shot.path !== 'string' ||
      typeof value.shot.width!=='number' || typeof value.shot.height!=='number' || typeof value.body!=='string') throw new Error('Invalid page comment');
  const {url,title,viewport,target,elements,cssEdits,textEdits} = value;
  const pick={url,title,viewport,target,elements,cssEdits,textEdits}, image=await readExternalShot(value.id);
  validateRequest('pageComments.add',{sessionId,id:value.id,body:value.body,png:image.slice('data:image/png;base64,'.length),pick});
  return {image,comment:{...(pick as PagePick),kind:'page',id:value.id,body:value.body,createdAt:row.updatedAt,
    root:typeof value.root==='string'?value.root:'',projectId:typeof value.projectId==='string'?value.projectId:'',
    provenance:{previewId:'chrome',sessionId,sessionTitle:typeof value.provenance.sessionTitle==='string'?value.provenance.sessionTitle:undefined},
    shot:{id:value.id,path:value.shot.path,width:value.shot.width,height:value.shot.height,thumbnail:image}}};
}

type Receiver = {ready:()=>boolean; apply:(text:string,image:string,id:string)=>Promise<void>; issue:(error:unknown)=>void};
export function receiveExternalComments(sessionId:string, zh:boolean, receiver:Receiver):()=>void {
  let live=true, busy=false, dirty=false;
  const refresh=async()=>{
    dirty=true;
    if(busy) return;
    busy=true;
    const drain=async()=>{
      while(live && dirty && receiver.ready()) {
        dirty=false;
        let after:string|undefined;
        do {
          const page: {drafts:ReviewDraft[];nextAfter?:string} = await request('reviewDrafts.list',{scopeProjectId:'chrome-composer',scopeRoot:sessionId,...(after?{after}:{})});
          for(const row of page.drafts) {
            if(!live || !receiver.ready()) return;
            const {comment,image}=await unpack(row,sessionId);
            if(!live || !receiver.ready()) return;
            const text=formatReviewComments([comment],{fileRoot:comment.root??''},zh);
            await receiver.apply(text,image,comment.id);
            const result=await request('reviewDrafts.delete',{draftId:row.draftId,expectedRevision:row.revision,operationId:operationId()});
            if(result.status==='conflict') throw new Error('Page comment changed');
          }
          after=page.nextAfter;
        } while(after && live && receiver.ready());
      }
    };
    try {
      if(globalThis.navigator?.locks) await navigator.locks.request('threadterm.chrome-composer:'+sessionId,drain);
      else await drain();
    } catch(error) { if(live) receiver.issue(error); }
    finally {busy=false;}
  };
  const unsubscribe=subscribeEvents(event=>{
    if(event.event==='state.changed' && isRecord(event.data) && event.data.kind==='reviewDrafts' && String(event.data.draftId).startsWith('chrome:')) void refresh();
  });
  void refresh();
  return ()=>{live=false;unsubscribe();};
}
