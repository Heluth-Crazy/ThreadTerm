export function cropBounds(rect, viewport, width, height) {
  const scaleX = width / viewport.width, scaleY = height / viewport.height;
  const left = Math.max(0, Math.floor(rect.x * scaleX)), top = Math.max(0, Math.floor(rect.y * scaleY));
  const right = Math.min(width, Math.ceil((rect.x + rect.width) * scaleX));
  const bottom = Math.min(height, Math.ceil((rect.y + rect.height) * scaleY));
  if (!(right > left && bottom > top)) throw new Error('changed');
  return [left, top, right-left, bottom-top];
}
export async function crop(capture, pick) {
  const bitmap = await createImageBitmap(await (await fetch(capture)).blob());
  try {
    const [left,top,width,height] = cropBounds(pick.target.rect,pick.viewport,bitmap.width,bitmap.height);
    for (let scale=Math.min(1,2048/Math.max(width,height)); scale>0; scale*=0.7) {
      const canvas=new OffscreenCanvas(Math.max(1,Math.round(width*scale)),Math.max(1,Math.round(height*scale)));
      canvas.getContext('2d').drawImage(bitmap,left,top,width,height,0,0,canvas.width,canvas.height);
      const blob=await canvas.convertToBlob({type:'image/png'});
      if (blob.size<=640*1024) {
        const bytes=new Uint8Array(await blob.arrayBuffer());
        let raw=''; for(let offset=0;offset<bytes.length;offset+=8192) raw+=String.fromCharCode(...bytes.subarray(offset,offset+8192));
        return btoa(raw);
      }
    }
    throw new Error('message_size');
  } finally {bitmap.close();}
}
