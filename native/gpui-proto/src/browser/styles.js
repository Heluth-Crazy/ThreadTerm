(({node, send}) => {
  const editable = ['color', 'background-color', 'font-size', 'font-weight', 'border-radius', 'display'];
  let transaction = null;

  function inspect(command) {
    const element = node(command.nodeRef);
    const properties = [];
    if (element) {
      const computed = getComputedStyle(element);
      const names = [...new Set([...editable, ...computed])].slice(0, 128);
      for (const name of names) {
        if (name.length <= 80) properties.push({name, value:computed.getPropertyValue(name).slice(0, 240)});
      }
    }
    send('design.styles', command.requestId, {nodeRef:command.nodeRef, properties});
  }

  function preview(command) {
    const {txnId,nodeRef,property,value,seq,requestId} = command;
    const result = (before,after,error) => send('design.styleResult', requestId, {
      txnId,seq,property,before,after,error
    });
    const element = node(nodeRef);
    if (!element) { result('', '', 'changed'); return; }
    if (!editable.includes(property) || typeof value !== 'string' ||
        value.length > 64 || !CSS.supports(property, value)) {
      result('', '', 'invalid');
      return;
    }
    if (!transaction) transaction = {
      id:txnId, nodeRef, element, originals:new Map(), applied:new Map(), seq:0
    };
    if (transaction.id !== txnId || transaction.element !== element || seq <= transaction.seq) return;
    transaction.seq = seq;
    const inline = element.style;
    if (!transaction.originals.has(property)) {
      transaction.originals.set(property, {
        value:inline.getPropertyValue(property),
        priority:inline.getPropertyPriority(property),
        // Do not depend on CSSStyleDeclaration's indexed-property iterator:
        // it differs across engines and can omit a longhand represented by a
        // shorthand declaration. getPropertyValue is the browser's canonical
        // answer for the inline declaration we will restore.
        present:inline.getPropertyValue(property) !== '' ||
          inline.getPropertyPriority(property) !== '',
        computed:getComputedStyle(element).getPropertyValue(property)
      });
    }
    inline.setProperty(property, value, 'important');
    transaction.applied.set(property, {
      value:inline.getPropertyValue(property),
      priority:inline.getPropertyPriority(property)
    });
    result(transaction.originals.get(property).computed, getComputedStyle(element).getPropertyValue(property));
  }

  function revert(command) {
    const {txnId,requestId} = command;
    if (transaction?.id === txnId) {
      const old = transaction;
      transaction = null;
      if (node(old.nodeRef) === old.element) {
        const inline = old.element.style;
        for (const [property, applied] of old.applied) {
          if (inline.getPropertyValue(property) !== applied.value ||
              inline.getPropertyPriority(property) !== applied.priority) continue;
          const original = old.originals.get(property);
          if (original.present) inline.setProperty(property, original.value, original.priority);
          else inline.removeProperty(property);
        }
      }
    }
    send('design.reverted', requestId, {txnId});
  }

  return command => {
    switch (command.type) {
      case 'design.inspect': inspect(command); break;
      case 'design.previewStyle': preview(command); break;
      case 'design.revertStyles': revert(command); break;
    }
  };
})
