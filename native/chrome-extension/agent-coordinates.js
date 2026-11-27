// DOM.getBoxModel and Input use viewport coordinates. Chrome's DOM hit test
// takes document coordinates. Reject offscreen points before applying scroll.
export function documentPoint(point, viewport) {
  const {x,y} = point;
  if (!viewport || viewport.scale !== 1 || ![x,y,viewport.pageX,viewport.pageY,viewport.clientWidth,viewport.clientHeight].every(Number.isFinite)
      || x < 0 || y < 0 || x >= viewport.clientWidth || y >= viewport.clientHeight) throw Error('browser_unavailable');
  return {...point,x:Math.round(x+viewport.pageX),y:Math.round(y+viewport.pageY)};
}
