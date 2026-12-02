const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const {runInNewContext} = require('node:vm');
const {test} = require('node:test');
const assert = require('node:assert/strict');

function style() {
  const data = new Map();
  return {
    [Symbol.iterator]: () => data.keys(),
    setProperty: (property, value, priority) => data.set(property, {value,priority}),
    removeProperty: property => data.delete(property),
    getPropertyValue: property => data.get(property)?.value ?? '',
    getPropertyPriority: property => data.get(property)?.priority ?? '',
  };
}

function fixture() {
  const results = [];
  const element = {style: style()};
  const nodes = new Map([['1', element]]);
  const computed = current => ({
    [Symbol.iterator]: () => ['opacity', 'color'][Symbol.iterator](),
    getPropertyValue: name => current.style.getPropertyValue(name) || 'computed default'
  });
  const context = {CSS: {supports: () => true}, getComputedStyle: computed};
  const source = readFileSync(join(__dirname, 'styles.js'), 'utf8');
  const hook = () => runInNewContext(source, context)({
    node: ref => nodes.get(ref), send: (...message) => results.push(message)
  });
  const deliver = hook();
  const preview = (property, value, seq, options = {}) => deliver({
    type:'design.previewStyle', txnId:4, nodeRef:'1', property, value, seq, requestId:seq, ...options
  });
  const revert = msg => (msg ?? deliver)({type:'design.revertStyles', txnId:4, requestId:9});
  return {element, nodes, results, preview, revert, hook};
}

test('missing inline declaration is removed and the earliest computed value survives a second preview', () => {
  const f = fixture();
  f.preview('color', 'blue', 1);
  f.preview('color', 'red', 2);
  assert.equal(f.element.style.getPropertyValue('color'), 'red');
  assert.equal(f.results[1][2].before, 'computed default');
  f.revert();
  assert.equal(f.element.style.getPropertyValue('color'), '');
});

test('restores original inline declaration with its priority', () => {
  const f = fixture();
  f.element.style.setProperty('color', 'white', 'important');
  f.preview('color', 'red', 1);
  f.revert();
  assert.equal(f.element.style.getPropertyValue('color'), 'white');
  assert.equal(f.element.style.getPropertyPriority('color'), 'important');
});

test('restores a shorthand-backed longhand even when style iteration omits it', () => {
  const f = fixture();
  // Some WebView CSSStyleDeclaration implementations do not expose every
  // longhand through its indexed iterator. Presence must come from the
  // property value, not iteration.
  f.element.style.setProperty('border-radius', '3px 7px', '');
  f.preview('border-radius', '9px', 1);
  f.revert();
  assert.equal(f.element.style.getPropertyValue('border-radius'), '3px 7px');
});

test('page edits during preview and replaced nodes are preserved', () => {
  const f = fixture();
  f.preview('color', 'red', 1);
  f.element.style.setProperty('color', 'black', '');
  f.revert();
  assert.equal(f.element.style.getPropertyValue('color'), 'black');

  const replacement = {style: style()};
  replacement.style.setProperty('color', 'yellow', 'important');
  f.preview('color', 'green', 2);
  f.nodes.set('1', replacement);
  f.revert();
  assert.equal(replacement.style.getPropertyValue('color'), 'yellow');
});

test('a fresh document has no transaction for an old revert', () => {
  const f = fixture();
  f.preview('color', 'red', 1);
  f.revert(f.hook());
  assert.equal(f.element.style.getPropertyValue('color'), 'red');
});
