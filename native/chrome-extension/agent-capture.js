import {BROWSER_AGENT_IMAGE_EDGE, BROWSER_AGENT_IMAGE_BYTES, BROWSER_AGENT_THUMBNAIL_EDGE,
  BROWSER_AGENT_THUMBNAIL_BYTES, browserAgentProvenance} from '../../desktop/src/browser/agentTypes.ts';

async function encode(bitmap, maxEdge, limit, thumbnail) {
  let ratio = Math.min(1, maxEdge / Math.max(bitmap.width, bitmap.height));
  for (let i = 0; i <= 12; i++) {
    const width = Math.max(1, Math.floor(bitmap.width * ratio)), height = Math.max(1, Math.floor(bitmap.height * ratio));
    const canvas = new OffscreenCanvas(width, height);
    canvas.getContext('2d').drawImage(bitmap, 0, 0, width, height);
    let blob;
    if (!thumbnail && !i) blob = await canvas.convertToBlob({type:'image/png'});
    if (!blob || blob.size > limit) blob = await canvas.convertToBlob({type:'image/jpeg', quality:thumbnail ? 0.65 : i ? 0.75 : 0.80});
    if (blob.size && blob.size <= limit) {
      const dataUrl = await new Promise((resolve,reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result); reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(blob);
      });
      return {width,height,mimeType:blob.type,dataUrl};
    }
    ratio *= 0.75;
  }
  throw Error('browser_read_failed');
}

export async function screenshot(command, fence) {
  const {data} = await command('Page.captureScreenshot', {format:'png',captureBeyondViewport:false});
  const blob = await (await fetch('data:image/png;base64,' + data)).blob();
  const bitmap = await createImageBitmap(blob);
  try {
    const image = await encode(bitmap, BROWSER_AGENT_IMAGE_EDGE, BROWSER_AGENT_IMAGE_BYTES, false);
    const thumb = await encode(bitmap, BROWSER_AGENT_THUMBNAIL_EDGE, BROWSER_AGENT_THUMBNAIL_BYTES, true);
    return {width:image.width,height:image.height,mimeType:image.mimeType,data:image.dataUrl.split(',')[1],
      provenance:{...browserAgentProvenance(fence),thumbnail:thumb.dataUrl}};
  } finally { bitmap.close(); }
}
