import test from 'node:test';
import assert from 'node:assert/strict';
import {METHODS,validateRequest,validateResult} from './index.ts';

const draft={draftId:'comment-1',draft:{id:'comment-1',body:'Saved'},revision:1,deleted:false,updatedAt:'2026-10-25T00:00:00Z'};

test('external page notes accept a bounded crop but no lease or arbitrary RPC',()=>{
 const id='9687ff4f-3b7d-4c48-925e-448d9cf4ced2';
 const params={sessionId:'chat',id,body:'More space',png:'aGVsbG8=',pick:{url:'https://example.test',title:'Test',viewport:{width:100,height:100},target:{type:'area',rect:{x:0,y:0,width:10,height:10},elements:[]}}};
 validateRequest('pageComments.add',params);validateResult('pageComments.add',{id});
 for(const patch of [{body:' '},{id:'../file'},{png:'a'.repeat(873817)},{leaseEpoch:1},{method:'runtime.shutdown'}]) assert.throws(()=>validateRequest('pageComments.add',{...params,...patch}));
});

test('revisioned review-draft requests and runtime-shaped results are bounded and typed',()=>{
 for(const method of ['reviewDrafts.list','reviewDrafts.upsert','reviewDrafts.delete','reviewDrafts.importLegacy','reviewDrafts.assetReferences']) assert.ok(METHODS.includes(method));
 validateRequest('reviewDrafts.list',{scopeProjectId:'project',scopeRoot:'root',after:'comment-0',limit:100});
 validateRequest('reviewDrafts.upsert',{draftId:'comment-1',draft:{id:'comment-1'},assetPaths:['shots/comment-1.png'],expectedRevision:0,operationId:'upsert'});
 validateRequest('reviewDrafts.delete',{draftId:'comment-1',expectedRevision:1,operationId:'delete'});
 validateRequest('reviewDrafts.importLegacy',{marker:'review-comments-local-storage-v1',drafts:[],complete:false,operationId:'partial'});
 validateRequest('reviewDrafts.assetReferences',{after:'shots/0.png',limit:100});
 validateResult('reviewDrafts.list',{drafts:[draft],nextAfter:'comment-1'});
 validateResult('reviewDrafts.upsert',{status:'conflict',draft});
 validateResult('reviewDrafts.delete',{status:'deleted',draftId:'comment-1',revision:2});
 validateResult('reviewDrafts.importLegacy',{imported:true,complete:false});
 validateResult('reviewDrafts.assetReferences',{paths:['shots/comment-1.png'],nextAfter:'shots/comment-1.png',legacyImportComplete:false});
 assert.throws(()=>validateResult('reviewDrafts.list',{drafts:[{...draft,scopeRoot:null}]}));
 assert.throws(()=>validateResult('reviewDrafts.assetReferences',{paths:[],nextAfter:null,legacyImportComplete:true}));
});
