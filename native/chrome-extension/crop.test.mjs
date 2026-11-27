import test from 'node:test';
import assert from 'node:assert/strict';
import {cropBounds} from './crop.js';

test('clamps viewport CSS pixels against the bitmap, without adding the scroll offset',()=>{
  assert.deepEqual(cropBounds({x:-5,y:70,width:30,height:40},{width:200,height:100},400,200),[0,140,50,60]);
  assert.deepEqual(cropBounds({x:10.5,y:11.5,width:5,height:5},{width:100,height:100},150,150),[15,17,9,8]);
  assert.throws(()=>cropBounds({x:110,y:0,width:5,height:5},{width:100,height:100},100,100));
});
