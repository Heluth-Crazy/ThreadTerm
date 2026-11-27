import assert from 'node:assert/strict';
import test from 'node:test';
import {receiveExternalComments} from './externalPageComments';
import {designNoteChips} from './designNoteChips';

test('a review event attaches a normal page note and acknowledges only after draft persistence',async()=>{
  const id=crypto.randomUUID(), sessionId='owner';
  let visible=false, reads=0, applies=0, removed=false, unsubscribed=false, notify:((event:unknown)=>void)|undefined;
  const row={draftId:'chrome:'+id,scopeRoot:sessionId,scopeProjectId:'chrome-composer',revision:1,draft:{
    kind:'page',id,body:'Adjust the spacing',provenance:{previewId:'chrome',sessionId},root:'D:/test',
    url:'https://example.test/',title:'Page',viewport:{width:800,height:600},target:{type:'area',rect:{x:10,y:20,width:30,height:40},elements:['button']},
    shot:{id,path:'D:/isolated/page-comment.png',width:30,height:40}
  }};
  let release!:()=>void, finished!:()=>void;
  const persisted=new Promise<void>(resolve=>{release=resolve;}), done=new Promise<void>(resolve=>{finished=resolve;});
  (globalThis as unknown as {window:unknown}).window={threadterm:{
    onEvent:(callback:(event:unknown)=>void)=>{notify=callback;return()=>{unsubscribed=true;};},
    request:async(method:string,params:Record<string,unknown>)=>{
      if(method==='reviewDrafts.list'){assert.equal(params.scopeRoot,sessionId);reads++;return {drafts:visible&&!removed?[row]:[]};}
      if(method==='attachment.read'){assert.equal(params.assetId,id);return {assetId:id,name:'page-comment.png',offset:0,eof:true,size:3,chunk:'YWJj'};}
      if(method==='reviewDrafts.delete'){assert.equal(params.expectedRevision,1);removed=true;finished();return {status:'deleted'};}
      throw new Error(method);
    }
  }};
  const stop=receiveExternalComments(sessionId,false,{ready:()=>true,apply:async(text,image)=>{
    applies++;assert.equal(designNoteChips(text)[0]?.shotId,id);assert.match(text,/Adjust the spacing/);
    assert.equal(image,'data:image/png;base64,YWJj');await persisted;
  },issue:error=>{throw error;}});
  await new Promise(resolve=>setTimeout(resolve,0));assert.equal(reads,1);
  visible=true;
  notify!({event:'state.changed',data:{kind:'reviewDrafts',draftId:row.draftId}});
  notify!({event:'state.changed',data:{kind:'reviewDrafts',draftId:row.draftId}});
  await new Promise(resolve=>setTimeout(resolve,0));assert.equal(applies,1);assert.equal(removed,false);
  release();await done;stop();assert.equal(unsubscribed,true);
});

test('switching chats while a screenshot is loading leaves the original draft pending',async()=>{
  const id=crypto.randomUUID(), sessionId='previous';
  let loaded!:()=>void, finishRead!:()=>void, applied=false;
  const loading=new Promise<void>(resolve=>{loaded=resolve;}), release=new Promise<void>(resolve=>{finishRead=resolve;});
  const calls:string[]=[];
  (globalThis as unknown as {window:unknown}).window={threadterm:{
    onEvent:()=>()=>{},
    request:async(method:string)=>{
      calls.push(method);
      if(method==='reviewDrafts.list')return {drafts:[{draftId:'chrome:'+id,scopeProjectId:'chrome-composer',scopeRoot:sessionId,draft:{
        id,kind:'page',provenance:{sessionId},body:'Keep this',url:'https://example.test',title:'Fixture',viewport:{width:80,height:80},
        target:{type:'area',rect:{x:0,y:0,width:5,height:5},elements:[]},shot:{id,path:'owned.png',height:5,width:5}}}]};
      if(method==='attachment.read'){loaded();await release;return {assetId:id,name:'page-comment.png',eof:true,offset:0,size:3,chunk:'YWJj'};}
      throw Error(method);
    }
  }};
  const stop=receiveExternalComments(sessionId,true,{ready:()=>true,apply:async()=>{applied=true;},issue:error=>{throw error;}});
  await loading;stop();finishRead();
  await new Promise(resolve=>setTimeout(resolve,0));
  assert.equal(applied,false);assert.deepEqual(calls,['reviewDrafts.list','attachment.read']);
});
