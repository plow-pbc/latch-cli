// Run in each document, every frame's included, before its own scripts: a
// shadow root the page asks for closed is made open, so latch's reader, in
// a world of its own, reads it as any other, while in the page's own world
// its host's `shadowRoot` stays null and the root's `mode` "closed". A
// closed root written in the page's markup is made before any script and
// stays closed.
(() => {
  const attach = Element.prototype.attachShadow;
  const shadowRoot = Object.getOwnPropertyDescriptor(Element.prototype, 'shadowRoot').get;
  const mode = Object.getOwnPropertyDescriptor(ShadowRoot.prototype, 'mode').get;
  const closed = new WeakSet();
  Element.prototype.attachShadow = function (init) {
    const root = attach.call(this, init?.mode === 'closed' ? Object.create(init, { mode: { value: 'open' } }) : init);
    if (init?.mode === 'closed') closed.add(this).add(root);
    return root;
  };
  Object.defineProperty(ShadowRoot.prototype, 'mode', {
    get() {
      return closed.has(this) ? 'closed' : mode.call(this);
    },
    configurable: true,
    enumerable: true,
  });
  Object.defineProperty(Element.prototype, 'shadowRoot', {
    get() {
      return closed.has(this) ? null : shadowRoot.call(this);
    },
    configurable: true,
    enumerable: true,
  });
})();
