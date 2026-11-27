import {pagePickerScript} from '../../desktop/src/pagePickerScript';

if (!globalThis.__threadTermChromePicker) {
  globalThis.__threadTermChromePicker = true;
  const pins=[];
  let pending, sequence=0;
  const paint=()=>{
    const visible=pins.map(({number,selector,rect,scroll})=>({number,target:{selector,rect:{...rect,x:rect.x+scroll[0]-scrollX,y:rect.y+scroll[1]-scrollY}}}));
    pagePickerScript('mark',undefined,false,undefined,{pins:visible});
  };
  const view = () => [location.href, innerWidth, innerHeight, scrollX, scrollY, devicePixelRatio,
    visualViewport?.offsetLeft, visualViewport?.offsetTop, visualViewport?.scale];
  chrome.runtime.onMessage.addListener((message, _sender, reply) => {
    if (message.type === 'view') { reply(view()); return; }
    if (message.type === 'accepted' && pending?.token===message.token) {
      pins.push({...pending,number:++sequence});
      if(pins.length>32) pins.shift();
      pending=undefined;paint();reply(true);return;
    }
    if (message.type !== 'pick') return;
    if (document.contentType === 'application/pdf' || document.querySelector('embed[type="application/pdf"]')) {reply(false); return;}
    void (async () => {
      pagePickerScript('mark',undefined,false,undefined,{pins:[]});
      const pick = await pagePickerScript('pick', undefined, false, undefined, {zh:message.zh});
      if (!pick) {paint();return;}
      const styles=pick.target.styles || {};
      for (const element of [pick.target,...(pick.elements || [])]) delete element.styles;
      const viewport = view();
      pending={token:message.token,selector:pick.target.selector,rect:pick.target.rect,scroll:[scrollX,scrollY]};
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      try {await chrome.runtime.sendMessage({type:'picked', token:message.token, pick, viewport, styles});}
      finally {paint();}
    })();
    reply(true);
  });
}
