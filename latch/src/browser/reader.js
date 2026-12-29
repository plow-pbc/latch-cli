// latch's page reader. It runs in an isolated world of each frame (the
// page's own scripts cannot see it or its globals), defines `__latch` once
// per document, and answers with plain JSON values.
//
// A snapshot keeps the elements it listed, by snapshot id, so a later call
// can find "element 7 of snapshot o3" again in the same document. A
// document that is replaced takes its snapshots with it.
(() => {
  if (globalThis.__latch) return;
  const MAX_TEXT = 100;
  const KEEP = 16;
  const snaps = new Map();

  const INTERACTIVE = [
    'a[href]', 'button', 'input:not([type=hidden])', 'select', 'textarea', 'summary',
    '[contenteditable=""]', '[contenteditable=true]', '[contenteditable=plaintext-only]',
    '[tabindex]:not([tabindex="-1"])', '[onclick]',
    '[role=button]', '[role=link]', '[role=checkbox]', '[role=radio]', '[role=tab]', '[role=menuitem]',
    '[role=option]', '[role=switch]', '[role=combobox]', '[role=textbox]', '[role=searchbox]',
    '[role=slider]', '[role=spinbutton]', '[role=treeitem]',
  ].join(',');
  const ROWS = 'tr, li, [role=row], [role=listitem], [role=gridcell], article, dd';
  const SECRET = /pass|secret|token|otp|one-time|cvv|cvc|cc-number|cc-csc|\bpin\b/i;

  const normalize = (text) => (text || '').replace(/\s+/g, ' ').trim();
  const clean = (text, max = MAX_TEXT) => {
    const flat = normalize(text);
    return flat.length > max ? flat.slice(0, max - 1) + '…' : flat;
  };

  const inputRole = (el) => {
    const type = (el.getAttribute('type') || 'text').toLowerCase();
    return {
      checkbox: 'checkbox', radio: 'radio', search: 'searchbox', range: 'slider', number: 'spinbutton',
      button: 'button', submit: 'button', reset: 'button', image: 'button', file: 'button',
    }[type] || 'textbox';
  };

  const role = (el) => {
    const explicit = el.getAttribute('role');
    if (explicit) return explicit.split(' ')[0];
    switch (el.localName) {
      case 'a': return 'link';
      case 'button': case 'summary': return 'button';
      case 'select': return el.multiple ? 'listbox' : 'combobox';
      case 'textarea': return 'textbox';
      case 'input': return inputRole(el);
    }
    return el.isContentEditable ? 'textbox' : 'generic';
  };

  const namedSecret = (el) => SECRET.test([el.getAttribute('autocomplete'), el.name, el.id].join(' '));
  // A field whose value latch never reads back: passwords, and fields
  // marked or named as secrets.
  const secret = (el) => {
    if (el.localName !== 'input' && el.localName !== 'textarea') return false;
    return (el.getAttribute('type') || '').toLowerCase() === 'password' || namedSecret(el);
  };

  // A label or row's text without the options of a dropdown inside it,
  // which are its choices, not its name.
  const ownText = (el) => {
    if (!el.querySelector('select, textarea')) return el.innerText || el.textContent;
    const copy = el.cloneNode(true);
    copy.querySelectorAll('select, textarea').forEach((control) => control.remove());
    return copy.textContent;
  };

  const byIds = (ids) => ids.split(/\s+/)
    .map((id) => document.getElementById(id))
    .filter(Boolean)
    .map((el) => el.innerText || el.textContent)
    .join(' ');

  // What a person sees of an element: its text less what is hidden in it,
  // such as a button's idle "Processing" label, drawn at opacity 0 and kept
  // from the page's readers until it is wanted.
  const unseen = (el) => el.getAttribute('aria-hidden') === 'true' || getComputedStyle(el).opacity === '0';
  const shownText = (el) => {
    if (![...el.querySelectorAll('*')].some(unseen)) return el.innerText || el.textContent;
    let text = '';
    for (const node of el.childNodes) {
      if (node.nodeType === Node.TEXT_NODE) text += node.textContent;
      if (node.nodeType !== Node.ELEMENT_NODE || unseen(node) || !rendered(node)) continue;
      const inline = getComputedStyle(node).display.startsWith('inline');
      text += inline ? shownText(node) : ` ${shownText(node)} `;
    }
    return text;
  };

  const fullName = (el) => {
    const labelledby = el.getAttribute('aria-labelledby');
    if (labelledby) { const text = normalize(byIds(labelledby)); if (text) return text; }
    const label = el.getAttribute('aria-label');
    if (label && label.trim()) return normalize(label);
    if (el.labels && el.labels.length) {
      const text = normalize([...el.labels].map(ownText).join(' '));
      if (text) return text;
    }
    if (el.localName === 'input') {
      const type = (el.getAttribute('type') || '').toLowerCase();
      // A field latch filled is never named by what it holds, even once
      // the page has made it a button.
      if (['button', 'submit', 'reset'].includes(type) && el.value && !filled.has(el)) return normalize(el.value);
      if (type === 'image' && el.alt) return normalize(el.alt);
      if (type === 'submit') return 'Submit';
    }
    if (!['input', 'select', 'textarea'].includes(el.localName)) {
      const text = normalize(shownText(el));
      if (text) return text;
      const img = el.querySelector('img[alt]');
      if (img && img.alt.trim()) return normalize(img.alt);
    }
    const own = normalize(el.getAttribute('placeholder') || el.getAttribute('title') || '');
    if (own || !['checkbox', 'radio'].includes(role(el))) return own;
    // A checkbox or radio with no name of its own, drawn on a selection
    // card: the text of the card around it, the nearest container with
    // text that holds no other checkbox or radio.
    for (let box = el.parentElement; box && box !== document.body; box = box.parentElement) {
      if (box.querySelectorAll('input[type=checkbox], input[type=radio], [role=checkbox], [role=radio]').length > 1) break;
      const text = normalize(box.innerText);
      if (text) return text;
    }
    return '';
  };
  const name = (el) => clean(fullName(el));

  const value = (el) => {
    if (secret(el)) return undefined;
    if (el.localName === 'select') {
      return clean([...el.selectedOptions].map((o) => o.label).join(', '));
    }
    if (el.localName === 'textarea') return clean(el.value, 200);
    if (el.localName === 'input' && inputRole(el) !== 'button' && !['checkbox', 'radio'].includes(el.type)) {
      return clean(el.value, 200);
    }
    if (el.isContentEditable) return clean(el.innerText, 200);
    return undefined;
  };

  const rendered = (el) => (el.checkVisibility ? el.checkVisibility({ visibilityProperty: true }) : el.getClientRects().length > 0);

  const fileInput = (el) => el.localName === 'input' && el.type === 'file';

  // Disabled as the page has it: itself, by a disabled fieldset around it,
  // or marked so for its readers.
  const isDisabled = (el) => el.matches(':disabled') || el.getAttribute('aria-disabled') === 'true';

  // Hidden from the page's readers: `aria-hidden` or inert, itself or by an
  // ancestor (checkouts carry such copies of their fields).
  const unread = (el) => !!el.closest('[aria-hidden="true"], [inert]');
  const visible = (el) => rendered(el) && !unread(el);

  // Whether `box` draws a ::before or ::after out of its flow, which can
  // lie over what it holds and take the clicks meant for it (one that
  // takes no pointer events is only drawn).
  const drawsOver = (box) => ['::before', '::after'].some((pseudo) => {
    const style = getComputedStyle(box, pseudo);
    return !['none', 'normal'].includes(style.content) && style.display !== 'none'
      && ['absolute', 'fixed'].includes(style.position) && style.pointerEvents !== 'none';
  });

  // Whether a click landing on `hit` reaches `el`: on it, inside it, on
  // one of its labels, or on a container around a checkbox or radio that
  // has no box or takes no pointer events itself, as a selection card's
  // whose whole box takes the click. A hit on a container of anything
  // else is something covering it, such as the container's ::before or
  // ::after drawn over it, or a container that never passes it the click.
  const hitsTarget = (hit, el) => {
    if (hit === el || el.contains(hit)) return true;
    if (el.labels && [...el.labels].some((l) => l.contains(hit))) return true;
    if (!hit.contains(el) || el.localName !== 'input' || !['checkbox', 'radio'].includes(el.type)) return false;
    if (drawsOver(hit)) return false;
    const r = el.getBoundingClientRect();
    return r.width === 0 || r.height === 0 || getComputedStyle(el).pointerEvents === 'none';
  };

  const offscreen = (rect) => rect.bottom < 0 || rect.right < 0 || rect.top > innerHeight || rect.left > innerWidth;

  // The whole text of the row an element is in.
  const rowText = (el) => {
    const row = el.parentElement && el.parentElement.closest(ROWS);
    return row ? normalize(ownText(row)) : '';
  };

  const describe = (el) => {
    const rect = el.getBoundingClientRect();
    const item = { role: role(el), name: name(el) };
    // A field holding a value latch filled from the vault never shows it;
    // one emptied since is an ordinary field again.
    const mine = filled.has(el) && !!current(el);
    if (mine) item.filled = true;
    const v = mine ? undefined : value(el);
    if (v !== undefined && v !== '') item.value = v;
    if (secret(el)) item.secret = true;
    if (el.localName === 'input' && ['checkbox', 'radio'].includes(el.type)) item.checked = el.checked;
    else if (!el.matches('input, select, textarea') && el.getAttribute('aria-checked')) item.checked = el.getAttribute('aria-checked') === 'true';
    if (el.getAttribute('aria-expanded')) item.expanded = el.getAttribute('aria-expanded') === 'true';
    if (isDisabled(el)) item.disabled = true;
    if (offscreen(rect)) item.offscreen = true;
    if (!rendered(el)) item.hidden = true;
    const text = clean(rowText(el), 160);
    if (text && text !== item.name) item.row = text;
    return item;
  };

  const read = (snap, limit, scopeSnap, scopeIndex) => {
    let root = document;
    if (scopeSnap) {
      const scoped = (snaps.get(scopeSnap) || [])[scopeIndex];
      if (!scoped || !scoped.isConnected) return { stale: true };
      root = scoped;
    }
    // A file input is often hidden behind a styled label; it is listed
    // anyway, since `upload` needs no click on it.
    const all = [...root.querySelectorAll(INTERACTIVE)]
      .filter((el) => (rendered(el) || fileInput(el)) && !unread(el));
    if (root !== document && root.matches && root.matches(INTERACTIVE)) all.unshift(root);
    const kept = all.slice(0, limit);
    snaps.set(snap, kept);
    while (snaps.size > KEEP) snaps.delete(snaps.keys().next().value);
    return {
      origin: self.origin === 'null' ? 'opaque' : self.origin,
      url: location.href,
      elements: kept.map(describe),
      // Each element's identity in this document, which latch keeps its
      // ref by from one reading to the next.
      ids: kept.map(uid),
      more: all.length > kept.length,
    };
  };

  // What a click meant for another element lands on instead: its role and
  // name, and for a frame, the site its address is on.
  const coverOf = (hit) => {
    const cover = { role: role(hit), name: name(hit) };
    if (hit.localName === 'iframe' || hit.localName === 'frame') {
      try { cover.frame = new URL(hit.src, location.href).origin; } catch { cover.frame = 'opaque'; }
    }
    return cover;
  };

  // A layer may cover the centre but leave part of the control exposed.
  // Require a direct hit: a descendant can activate a different control.
  const exposedPoint = (el) => {
    if (role(el) === 'slider') return null;
    const control = el.closest('label')?.control;
    if (control && control !== el) return null;
    for (const line of el.getClientRects()) {
      const left = Math.max(0, line.left), right = Math.min(innerWidth, line.right);
      const top = Math.max(0, line.top), bottom = Math.min(innerHeight, line.bottom);
      if (left >= right || top >= bottom) continue;
      const dx = Math.min(4, (right - left) / 2), dy = Math.min(4, (bottom - top) / 2);
      for (const px of [left + dx, right - dx, (left + right) / 2]) {
        for (const py of [top + dy, bottom - dy, (top + bottom) / 2]) {
          if (document.elementFromPoint(px, py) === el) {
            return { x: px, y: py };
          }
        }
      }
    }
    return null;
  };

  // Where a click on `el` lands, in this frame's viewport, and whether it
  // reaches it there: its centre, or for a link that wraps onto several
  // lines (whose box's centre may fall between them) the middle of the
  // first line that does.
  const aim = (el, edges) => {
    const rect = el.getBoundingClientRect();
    const reachesAt = (px, py) => {
      const hit = document.elementFromPoint(px, py);
      return !!hit && hitsTarget(hit, el);
    };
    const [x, y] = [rect.left + rect.width / 2, rect.top + rect.height / 2];
    if (reachesAt(x, y)) return { rect, x, y, reaches: true };
    for (const line of el.getClientRects()) {
      const [lx, ly] = [line.left + line.width / 2, line.top + line.height / 2];
      if (line.width > 0 && line.height > 0 && reachesAt(lx, ly)) {
        return { rect, x: lx, y: ly, reaches: true };
      }
    }
    const edge = edges && exposedPoint(el);
    if (edge) return { rect, ...edge, reaches: true };
    return { rect, x, y, reaches: false };
  };

  // Brings element `index` of `snap` into view and reports where to click
  // it (`aim`), and whether it `scrolled` to get there. It scrolls only as
  // far as a click needs, since a scroll can move the page under it (a
  // header that sticks once the page scrolls): an element already in view
  // stays where it is, and one a click would not reach at the nearest edge
  // is centred. With `centre` it is centred anyway: a frame cannot see what
  // the page around it draws over it.
  const locate = (snap, index, centre) => {
    const el = (snaps.get(snap) || [])[index];
    if (!el || !el.isConnected) return { gone: true };
    if (!rendered(el)) return { hidden: true };
    const before = el.getBoundingClientRect();
    const scroll = (to) => el.scrollIntoView({ block: to, inline: to, behavior: 'instant' });
    scroll(centre ? 'center' : 'nearest');
    let at = aim(el, centre);
    if (!at.reaches && !centre) {
      scroll('center');
      at = aim(el, true);
    }
    const { rect, x, y, reaches } = at;
    const top = reaches ? null : document.elementFromPoint(x, y);
    return {
      x, y, width: rect.width, height: rect.height,
      scrolled: rect.left !== before.left || rect.top !== before.top,
      covered: !reaches,
      cover: !reaches && top ? coverOf(top) : undefined,
      disabled: isDisabled(el),
      kind: el.localName === 'select' ? 'select'
        : (el.localName === 'input' && el.type === 'file') ? 'file'
        : textLike(el) ? 'text' : 'other',
      options: el.localName === 'select' ? [...el.options].map((o) => o.label) : undefined,
    };
  };

  const element = (snap, index) => {
    const el = (snaps.get(snap) || [])[index];
    return el && el.isConnected ? el : null;
  };

  // --- Fills -------------------------------------------------------------
  // A fill is prepared on one document and refused on any other: `token`
  // names this one. `filled` holds the elements a vault value went into,
  // so latch can tell whether one is still on the page, and clear them.
  const token = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
  const filled = new Set();
  // What a field held when a fill's keys were to type over it.
  const typedOver = new WeakMap();

  const textLike = (el) => el.localName === 'textarea' || el.isContentEditable
    || (el.localName === 'input' && inputRole(el) !== 'button'
      && !['checkbox', 'radio', 'file', 'hidden', 'range', 'color'].includes(el.type));
  // By its type as the browser reads it: a button with none, or an unknown one, submits.
  const isSubmit = (el) => el.matches('button, input') && ['submit', 'image'].includes(el.type);
  // Something drawn over a field that keeps a person from it: a control, a
  // frame or a dialog of its own, not a part of the field's own control or
  // dialog. A floating label or a page's fixed footer is none of these.
  const LAYERS = `${INTERACTIVE}, iframe, frame, dialog, [role=dialog], [role=alertdialog]`;
  const layerOver = (hit, el) => {
    const layer = hit.closest(LAYERS);
    return !!layer && !layer.contains(el);
  };

  // What, such as a modal or a banner, covers `el` so a click could not
  // reach it now (`coverOf` the element on top), or null. For a vault
  // value (`value`), which goes into a text field with no click, only a
  // layer (above) covers one. Off-screen elements are never
  // covered: a click scrolls them into view first. A link that wraps onto
  // several lines is tried at the middle of each line, not of the box
  // around them.
  const cover = (el, value = false) => {
    if (!rendered(el) || offscreen(el.getBoundingClientRect())) return null;
    const field = value && textLike(el);
    if (!field && aim(el, true).reaches) return null;
    let top = null;
    const reachesAt = (rect) => {
      const x = Math.min(Math.max(rect.left + rect.width / 2, 0), innerWidth - 1);
      const y = Math.min(Math.max(rect.top + rect.height / 2, 0), innerHeight - 1);
      const hit = document.elementFromPoint(x, y);
      const reaches = !hit || hitsTarget(hit, el) || (field && !layerOver(hit, el));
      top ??= reaches ? null : hit;
      return reaches;
    };
    const lines = [...el.getClientRects()].filter((r) => r.width > 0 && r.height > 0 && !offscreen(r));
    return (lines.length ? lines : [el.getBoundingClientRect()]).some(reachesAt) ? null : coverOf(top);
  };
  const covered = (el) => cover(el) !== null;

  const inputType = (el) => el.localName === 'input' ? (el.getAttribute('type') || 'text').toLowerCase() : '';

  const cardHint = (field) => {
    if (field.name.startsWith('cc-')) return field.name;
    if (/^card[ _-]?number$/i.test(field.name)) return 'cc-number';
    if (/^(?:card[ _-]?)?expir(?:y|ation)(?:[ _-]?date)?$/i.test(field.name)) return 'cc-exp';
    return '';
  };

  // For a named, masked code, report the preceding number and up to
  // two expiry controls. The host interprets their hints, never values.
  const beforeCode = (el) => {
    if (el.type !== 'password') return;
    const code = /^(?:card[ _-]?)?(?:cvv2?|cvc2?|security[ _-]?code)$/i;
    if (/password/i.test(name(el)) || (!code.test(el.name) && !code.test(name(el)))) return;
    const dialog = 'dialog, [role=dialog]';
    const scope = el.form || el.closest(dialog);
    if (!scope) return;
    const fields = el.form ? owned(el.form) : [...scope.querySelectorAll(NATIVE)];
    return fields.slice(0, fields.indexOf(el)).filter((f) => f.localName !== 'button' && visible(f))
      .slice(-3).reverse().map((f) => {
        if (!el.form && (f.form || f.closest(dialog) !== scope)) return {};
        return { autocomplete: f.getAttribute('autocomplete') || '', named: cardHint(f), type: inputType(f) };
      });
  };

  // What a fill needs to know of one element, from the page's own markup:
  // its tag and input type, its `autocomplete` attribute, its form (an
  // index into the document's forms), whether it is a submit button or a
  // button or link at all, its role and name, and whether a value could go
  // into it now. Never its value.
  const controlOf = (el) => {
    const form = el.form || el.closest('form');
    const r = role(el);
    const over = cover(el, true);
    return {
      // Editable first: a textarea made contenteditable takes its value as
      // text too, which its name and the page's text show.
      tag: el.isContentEditable ? 'editable' : el.localName,
      type: inputType(el),
      autocomplete: el.getAttribute('autocomplete') || '',
      before_code: beforeCode(el),
      form: form ? [...document.forms].indexOf(form) : -1,
      submit: isSubmit(el),
      clickable: r === 'button' || r === 'link',
      role: r,
      name: name(el),
      max_length: el.maxLength > 0 ? el.maxLength : null,
      hidden: !visible(el),
      disabled: isDisabled(el),
      readonly: !!el.readOnly,
      covered: over !== null,
      cover: over ?? undefined,
    };
  };

  // Every element of snapshot `snap`, as a fill sees it.
  const controls = (snap) => {
    const elements = snaps.get(snap) || [];
    // A scope or element limit can leave a checkout's password input
    // outside the snapshot while keeping its username and submit button.
    const missing = new Set([...document.querySelectorAll('input[type=password]')]
      .filter((el) => el.form && visible(el) && !elements.includes(el)).map((el) => el.form));
    return {
      origin: self.origin === 'null' ? 'opaque' : self.origin,
      controls: elements.map((el) => el.isConnected
        ? { ...controlOf(el), missing_password: missing.has(el.form) } : { gone: true }),
    };
  };

  // The page's rendered fields as one mark, which changes when the page
  // moves to another stage of a sign-in, and whether one asks for a
  // password or a code.
  const stageMark = () => {
    const shown = [...document.querySelectorAll('input:not([type=hidden]), textarea, select')]
      .filter(visible);
    const tokens = (el) => (el.getAttribute('autocomplete') || '').toLowerCase().split(/\s+/);
    return {
      mark: shown.map((el) => [el.localName, (el.getAttribute('type') || '').toLowerCase(),
        el.getAttribute('autocomplete') || '', el.name || el.id || ''].join('/')).join('|'),
      asks: shown.some((el) => (el.getAttribute('type') || '').toLowerCase() === 'password'
        || tokens(el).includes('one-time-code')),
    };
  };

  // What a sign-in page shows after a submit, for the agent to read the
  // outcome by: its password and username fields (empty or not, never
  // their values) and the errors it shows (alerts, and the error messages
  // of fields it marks invalid).
  const shownErrors = () => {
    const errors = [];
    const add = (el) => {
      const text = el && visible(el) ? clean(el.innerText, 160) : '';
      if (text && !errors.includes(text)) errors.push(text);
    };
    document.querySelectorAll('[role=alert], [aria-live=assertive]').forEach(add);
    document.querySelectorAll('[aria-invalid=true]').forEach((field) => {
      const ids = field.getAttribute('aria-errormessage') || field.getAttribute('aria-describedby') || '';
      ids.split(/\s+/).filter(Boolean).forEach((id) => add(document.getElementById(id)));
    });
    return errors.slice(0, 3);
  };
  const signInShown = () => {
    const shownField = (selector) => [...document.querySelectorAll(selector)]
      .find(visible);
    const state = (el) => (el ? (el.value ? 'filled' : 'empty') : null);
    return {
      password: state(shownField('input[type=password]')),
      username: state(shownField('input[autocomplete~=username], input[autocomplete~=email], input[type=email]')),
      errors: shownErrors(),
    };
  };

  // What this frame's page itself marks, by field name and never a value:
  // its required fields left empty, its invalid fields and its own error
  // text. A page that marks nothing says nothing about its form.
  const marks = () => {
    const fields = [...document.querySelectorAll('input, select, textarea, [role=textbox], [role=combobox], [role=searchbox]')]
      .filter((el) => el.type !== 'hidden' && !isDisabled(el) && visible(el));
    // A native required field is missing what the browser says it is (a
    // radio group with one checked is not); one required only for its
    // readers, when it is empty.
    const empty = (el) => (['checkbox', 'radio'].includes(el.type) ? !el.checked : !current(el));
    const missing = (el) => (el.required ? !!el.validity?.valueMissing
      : el.getAttribute('aria-required') === 'true' && empty(el));
    const named = (list) => [...new Set(list.map(name).filter(Boolean))].slice(0, 8);
    return {
      required_empty: named(fields.filter(missing)),
      invalid: named(fields.filter((el) => el.getAttribute('aria-invalid') === 'true' || (el.validity && !el.validity.valid))),
      errors: shownErrors(),
    };
  };

  // What a click shows it did, to compare with what the page showed before
  // it. It leaves the frame only as a comparison: never the text itself.
  const seen = () => {
    const states = [...document.querySelectorAll('[aria-expanded], [aria-selected], [aria-pressed], [aria-checked], input[type=checkbox], input[type=radio]')]
      .map((el) => [el.checked, ...['expanded', 'selected', 'pressed', 'checked'].map((state) => el.getAttribute(`aria-${state}`))]);
    const text = document.body ? document.body.innerText : '';
    let hash = 0;
    for (let at = 0; at < text.length; at += 1) hash = (hash * 31 + text.charCodeAt(at)) | 0;
    return JSON.stringify([text.length, hash, document.querySelectorAll(':disabled').length, states]);
  };

  // Fields whose markup marks them secret, which a note never fills.
  const SECRET_TOKENS = ['current-password', 'new-password', 'one-time-code', 'cc-number', 'cc-csc'];
  const markedSecret = (el) => (el.getAttribute('type') || '').toLowerCase() === 'password'
    || (el.getAttribute('autocomplete') || '').toLowerCase().split(/\s+/).some((t) => SECRET_TOKENS.includes(t));

  // Where a value would go, and what the field says about its format.
  const fillTarget = (snap, index) => {
    const el = element(snap, index);
    if (!el) return { gone: true };
    return {
      ...controlOf(el),
      origin: self.origin === 'null' ? 'opaque' : self.origin,
      token,
      kind: el.localName === 'select' ? 'select' : textLike(el) ? 'text' : 'other',
      placeholder: el.getAttribute('placeholder') || '',
      page_secret: markedSecret(el),
    };
  };

  // A US state or territory by its USPS code or its name.
  const STATES = new Map('AL Alabama|AK Alaska|AS American Samoa|AZ Arizona|AR Arkansas|CA California|CO Colorado|CT Connecticut|DE Delaware|DC District of Columbia|FL Florida|GA Georgia|GU Guam|HI Hawaii|ID Idaho|IL Illinois|IN Indiana|IA Iowa|KS Kansas|KY Kentucky|LA Louisiana|ME Maine|MD Maryland|MA Massachusetts|MI Michigan|MN Minnesota|MS Mississippi|MO Missouri|MT Montana|NE Nebraska|NV Nevada|NH New Hampshire|NJ New Jersey|NM New Mexico|NY New York|NC North Carolina|ND North Dakota|MP Northern Mariana Islands|OH Ohio|OK Oklahoma|OR Oregon|PA Pennsylvania|PR Puerto Rico|RI Rhode Island|SC South Carolina|SD South Dakota|TN Tennessee|TX Texas|UT Utah|VT Vermont|VI Virgin Islands|VA Virginia|WA Washington|WV West Virginia|WI Wisconsin|WY Wyoming'
    .split('|').flatMap((pair) => [[pair.slice(0, 2).toLowerCase(), pair.slice(3)], [pair.slice(3).toLowerCase(), pair.slice(3)]]));
  const stateOf = (text) => STATES.get(text.trim().toLowerCase());
  // The state an option is: its value and its text both name it.
  const optionState = (o) => {
    const state = stateOf(o.label);
    return state && stateOf(o.value) === state ? state : undefined;
  };
  // On a list of states alone (blank placeholders aside), a state's name
  // picks the option of its code and its code the option of its name: the
  // one option that is that state, or none.
  const stateMatch = (options, want) => {
    const state = stateOf(want);
    if (!state || !options.every((o) => !o.value || optionState(o))) return undefined;
    const named = options.filter((o) => optionState(o) === state);
    return { option: named.length === 1 ? named[0] : undefined };
  };

  const setValue = (el, value) => {
    if (el.localName === 'select') {
      const want = String(value).trim().toLowerCase();
      const number = /^\d+$/.test(want) ? Number(want) : null;
      const options = [...el.options];
      const byState = stateMatch(options, want);
      const match = byState ? byState.option : options.find((o) => o.value.toLowerCase() === want || o.label.toLowerCase() === want)
        || (number !== null && options.find((o) => /^\d+$/.test(o.value.trim()) && Number(o.value) === number))
        || (number !== null && options.find((o) => /^\d+$/.test(o.label.trim()) && Number(o.label) === number));
      if (!match) return false;
      el.selectedIndex = options.indexOf(match);
    } else if (el.isContentEditable) {
      el.textContent = value;
    } else {
      // The prototype's own setter, so frameworks that watch `value` see it.
      const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set;
      setter.call(el, value);
    }
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  };
  const current = (el) => (el.isContentEditable ? el.textContent : el.value);
  // Whether a field holding `held` holds `wanted`: the same characters in
  // the same order, with only the separators a field adds as it formats a
  // value between them (a code as "123 456", a date with slashes). By code
  // point, so an astral character is one.
  const SEPARATORS = new Set([' ', '\u00a0', '-', '/', '.', '(', ')', '+']);
  const keeps = (held, wanted) => {
    if (held === wanted) return true;
    if (wanted === '') return false;
    const want = Array.from(wanted);
    let i = 0;
    for (const ch of held) {
      if (i < want.length && ch === want[i]) i++;
      else if (!SEPARATORS.has(ch)) return false;
    }
    return i === want.length;
  };
  // For a value sites format as they like (a card's number and expiry),
  // the separators either side puts between its characters are set aside:
  // one stored with spaces is kept by a field that drops them. The GET
  // guards (`cdp.rs`, `helper.mjs`) match every value so.
  const bare = (text) => Array.from(text).filter((ch) => !SEPARATORS.has(ch)).join('');
  const keepsFormatted = (held, wanted) => held === wanted || (bare(wanted) !== '' && bare(held) === bare(wanted));

  // The field a value goes into, checked again: its element, document and
  // origin, and (the page can make a field editable after the fill was
  // checked, e.g. from an earlier field's input handler) its kind.
  const fillable = (snap, index, origin, expected) => {
    const el = element(snap, index);
    if (!el) return { refused: 'the field is gone' };
    if (expected !== token) return { refused: 'the document was replaced' };
    if ((self.origin === 'null' ? 'opaque' : self.origin) !== origin) return { refused: 'the origin changed' };
    if (el.isContentEditable) return { refused: 'the field became an editable region' };
    return { el };
  };

  // Checks the field, then sets the value in one step. Answers whether the
  // field holds it, never the value.
  const fill = (snap, index, value, origin, expected, formatted) => {
    const { el, refused } = fillable(snap, index, origin, expected);
    if (refused) return { refused };
    if (!setValue(el, value)) return { refused: 'no option matches' };
    if (value) filled.add(el); else filled.delete(el);
    return held(el, value, formatted);
  };

  // A text field takes a value as a person types it: `typeStart` checks
  // the field, focuses it and sets `head` (all but the value's last keys,
  // usually nothing); the engine's own keys type the rest, each after
  // `typeKey`; `typeEnd` answers whether the field holds the value. Any
  // other field (`assign`) is filled in one step.
  const TYPED = ['text', 'email', 'password', 'search', 'tel', 'url', 'number'];
  const typeStart = (snap, index, head, origin, expected) => {
    const { el, refused } = fillable(snap, index, origin, expected);
    if (refused) return { refused };
    if (el.localName !== 'textarea' && !(el.localName === 'input' && TYPED.includes(el.type))) return { assign: true };
    el.focus();
    if (!focused(el)) return { assign: true };
    filled.add(el);
    typedOver.delete(el);
    // A field the page shows something for while it holds text (X's Log in
    // button) is never emptied on the way: the keys type over what it holds.
    if (head === '' && current(el) !== '') {
      typedOver.set(el, current(el));
      el.select();
    }
    else if (current(el) !== head) setValue(el, head);
    return { caret: caretAt(el, head.length) };
  };
  // Before each key: the field still has the focus, and its caret is where
  // the typing left it. A field that puts its caret back at the start, as
  // some do on each change, would take the keys in reverse.
  const typeKey = (snap, index, caret, expected) => {
    const el = element(snap, index);
    if (!el || expected !== token) return { refused: 'the field is gone' };
    if (!focused(el)) el.focus();
    if (!focused(el)) return { refused: 'the field lost the focus' };
    return { caret: caretAt(el, caret) };
  };
  // A field that took none of the keys, or only the first ones, gets the
  // value in one step, unless the page moved the focus away: the keys it
  // lacks went into another field.
  const typeEnd = (snap, index, value, expected, formatted) => {
    const el = element(snap, index);
    if (!el || expected !== token) return { refused: 'the field is gone' };
    const now = current(el);
    if (now !== value && (value.startsWith(now) || now === typedOver.get(el))) {
      if (!focused(el)) return { refused: 'the keys went into another field' };
      setValue(el, value);
    }
    return held(el, value, formatted);
  };
  // Whether `el` is its document's active element. Keys go to it only
  // while its frame holds the page's focus too, which latch asks the
  // engine (`holds_focus`): a frame keeps its active element when another
  // frame takes the focus.
  const focused = (el) => el.getRootNode().activeElement === el;
  // The field's caret, moved to the end if it is before `expected`; null
  // for a field with none (an email or number input).
  const caretAt = (el, expected) => {
    try {
      if (el.selectionStart === null) return null;
      if (el.selectionStart < expected) el.setSelectionRange(el.value.length, el.value.length);
      return el.selectionStart;
    } catch {
      return null;
    }
  };

  // Whether the field holds `value` (`formatted`: a value sites format as
  // they like), never the value.
  const held = (el, value, formatted) => {
    const same = formatted ? keepsFormatted : keeps;
    if (el.localName === 'select' || same(current(el), value)) return { held: true };
    // A single-line field drops line breaks, as it does from a paste: it
    // holds the value less them, which is what a person would have got.
    const unbroken = value.replace(/[\r\n]/g, '');
    if (el.localName === 'input' && unbroken !== value && same(current(el), unbroken)) {
      return { held: true, dropped_breaks: true };
    }
    // What the page did with it, never what it holds.
    const now = bare(current(el));
    const whole = bare(value);
    const page = now === '' ? 'cleared' : now !== whole && whole.startsWith(now) ? 'cut_short' : 'changed';
    return { held: false, page };
  };

  // How many filled elements still hold something.
  const holding = () => [...filled].filter((el) => el.isConnected && current(el)).length;
  // Empties every filled field. They stay watched: a page that puts a
  // value back still counts as holding it.
  const clearFilled = () => {
    for (const el of [...filled]) {
      if (!el.isConnected) { filled.delete(el); continue; }
      if (el.localName === 'select') { filled.delete(el); continue; }
      setValue(el, '');
    }
    return holding();
  };

  // A page that is left takes nothing filled with it: neither the back
  // button's copy of it nor the browser's restored form brings a value back.
  // `pagehide` comes once the next page has replaced this one, so a form
  // that was sent has gone whole. Values are set bare: no event reaches a
  // page that is leaving.
  addEventListener('pagehide', () => {
    for (const el of filled) {
      if (el.isContentEditable) el.textContent = '';
      else if (el.localName !== 'select') el.value = '';
    }
  });

  // Hides each filled field whole (`on`), for a screenshot, at once, and
  // puts the field's own style back after it.
  const BLANKED = { opacity: '0', transition: 'none' };
  // Each blanked field: its own value and priority of each property, and
  // the blanking value as the page holds it.
  const blanked = new Map();
  const blankFilled = (on) => {
    if (on) {
      for (const el of filled) {
        if (!el.isConnected || blanked.has(el)) continue;
        const kept = Object.keys(BLANKED).map((p) => [p, el.style.getPropertyValue(p), el.style.getPropertyPriority(p)]);
        for (const [p, v] of Object.entries(BLANKED)) el.style.setProperty(p, v, 'important');
        blanked.set(el, { kept, set: Object.keys(BLANKED).map((p) => [p, el.style.getPropertyValue(p)]) });
      }
      return blanked.size;
    }
    for (const [el, { kept }] of blanked) {
      for (const [p, was, priority] of kept) {
        if (was) el.style.setProperty(p, was, priority); else el.style.removeProperty(p);
      }
    }
    blanked.clear();
    return 0;
  };
  // Whether every field blanked still is: a page that took the blanking
  // off during the picture showed the value in it.
  const stillBlank = () => [...blanked].every(([el, { set }]) => !el.isConnected
    || set.every(([p, v]) => el.style.getPropertyValue(p) === v
      && el.style.getPropertyPriority(p) === 'important'));

  // Non-secret fields as lines, for a judgement of what the page shows.
  const FIELD_ROLES = ['textbox', 'searchbox', 'combobox', 'spinbutton', 'checkbox', 'radio'];
  const fields = (max) => [...document.querySelectorAll(INTERACTIVE)]
    .filter((el) => rendered(el) && FIELD_ROLES.includes(role(el)) && !secret(el) && !filled.has(el))
    .slice(0, max)
    .map((el) => {
      const item = describe(el);
      const state = 'checked' in item ? (item.checked ? 'checked' : 'not checked')
        : (item.value ? JSON.stringify(item.value) : 'empty');
      return `${item.role} "${item.name}": ${state}`;
    });

  // What a consequential action acts on, as it is judged and confirmed:
  // the element (for Enter, its form's submit control, else the form), an
  // identity that tells it from every other element in this document, and
  // the lines of the section around it: the dialog, section, article or
  // main part of the page it is in, or, when those lines miss it, the aside
  // in it that holds its whole form (around its form, so the total
  // or the item a checkout form submits is among them), else its form.
  const uids = new WeakMap();
  let nextUid = 0;
  const uid = (el) => {
    if (!uids.has(el)) uids.set(el, ++nextUid);
    return uids.get(el);
  };
  const formName = (form) => normalize(form.getAttribute('aria-label') || form.getAttribute('name'));
  const formOf = (form) => ({ role: 'form', name: clean(formName(form)) });
  // The part of the page an action is judged in, and its first lines: the
  // dialog, section, article or main part `around` is in, else the form
  // `around` is in; or, when those lines miss a shown aside within that
  // part holding both `around` and its whole `form`, that aside.
  const linesOf = (region) => {
    const full = region.innerText.split('\n').map((line) => clean(line, Infinity)).filter(Boolean);
    const lines = full.slice(0, 20).map((line) => clean(line, 160));
    return { region, lines, complete: lines.length === full.length && lines.every((line, i) => line === full[i]) };
  };
  const contextOf = (around, form) => {
    const part = around.closest('dialog, [role=dialog], section, article, main');
    const region = part || around.closest('form') || document.body;
    const shown = linesOf(region);
    const aside = form?.closest('aside');
    if (part && aside?.contains(around) && part.contains(aside) && rendered(aside)) {
      const panel = linesOf(aside);
      const covers = shown.lines.some((_, start) => panel.lines.every((line, at) => shown.lines[start + at] === line));
      if (!covers) return panel;
      shown.complete &&= panel.complete;
    }
    return shown;
  };
  // The native controls `form` owns, in document order, wherever they are drawn.
  const NATIVE = 'input, select, textarea, button';
  const owned = (form) => [...form.getRootNode().querySelectorAll(NATIVE)].filter((f) => f.form === form);
  const isField = (f) => f.isContentEditable || [...FIELD_ROLES, 'switch', 'slider'].includes(role(f));
  // What a field holds: a custom editable region's text, else its value, a
  // native one's even where its text is editable.
  const fieldText = (f) => f.isContentEditable && !f.matches(NATIVE) ? f.innerText : f.value ?? '';
  const ariaValue = (f) => f.getAttribute('aria-valuenow');
  // `fields` as the judge is shown them: a secret or vault-filled one only
  // as hidden, and a native one with the name it is submitted under.
  const submitted = (fields) => fields.map((f) => {
    const item = describe(f);
    const sentAs = f.matches(NATIVE) && f.name ? ` (submitted as ${JSON.stringify(f.name.slice(0, MAX_TEXT))})` : '';
    const label = `${item.role} ${JSON.stringify(item.name)}${sentAs}`;
    if (item.secret || item.filled) return { label, state: '(hidden)' };
    if ('checked' in item) return { label, state: item.checked ? 'checked' : 'not checked' };
    const text = f.localName === 'select'
      ? JSON.stringify([...f.selectedOptions].map((o) => ({ label: o.label, value: namedSecret(f) ? '(hidden)' : o.value, disabled: o.matches(':disabled') })))
      : String(fieldText(f) || (!f.matches(NATIVE) && ariaValue(f)) || '');
    return text.trim() ? { label, text } : { label, state: 'empty' };
  });
  // What submitting sends, which the confirmation is bound to: the state of
  // each control as it stands, a secret or vault-filled one only as hidden,
  // a choice by the values it submits and a file as itself, and which of
  // them submits it; and where: the link's target, or the form's destination
  // attributes and its submitter's overrides, against the document's base
  // and address. Read without running any of the page's code.
  const attrs = (el, names) => names.map((a) => el && Element.prototype.getAttribute.call(el, a));
  const destination = (form, by) => {
    const [override] = attrs(by, ['formaction']);
    const action = override ?? attrs(form, ['action'])[0];
    try {
      return new URL(action || location.href, document.baseURI);
    } catch {
      return null;
    }
  };
  // An address as the judge is shown it: a query can hold a site's credential.
  const place = (url) => url.host ? url.origin + url.pathname : url.protocol;
  const sent = (controls, form, by, el, to) => ({
    sameOrigin: !form || (to?.protocol === location.protocol && to.origin === location.origin),
    form: form && uid(form),
    by: controls.indexOf(by),
    to: [...attrs(el.closest('a'), ['href', 'xlink:href']), ...attrs(form, ['action', 'method', 'target', 'enctype']),
      ...attrs(by, ['formaction', 'formmethod', 'formtarget', 'formenctype']), document.baseURI, location.href],
    state: controls.map((f) => [f.name, f.type, f.matches(':disabled'), describe(f).checked,
      secret(f) || filled.has(f) ? '(hidden)'
        : f.localName === 'select' ? [...f.selectedOptions].filter((o) => !o.matches(':disabled')).map((o) => o.value)
          : f.files ? [...f.files].map((file) => [uid(file), file.name, file.size]) : [fieldText(f), ariaValue(f)]]),
  });
  // A click is judged with the element's state (a collapsed section, an
  // unchecked option) and, on a form's submit control, the form it submits.
  // With `fields`, also the fields it submits, and what submitting sends.
  const review = (snap, index, enter, fields) => {
    const el = element(snap, index);
    if (!el) return null;
    const nativeButton = el.matches('button,input[type=button],input[type=submit]') && !el.closest('a,label') && !isDisabled(el);
    const { role: r, name: n, row, checked, expanded } = describe(el);
    // What submits it: the submit control it is or is drawn in, or for Enter
    // in a field its form's first submit control, as the browser picks it.
    const button = el.matches('input') ? el : el.closest('button') || el;
    const form = button.form || el.closest('form');
    const native = form && owned(form);
    const by = button.form && isSubmit(button) ? button : (enter && native?.find(isSubmit)) || null;
    const around = enter ? by || form || el : el;
    const actsOn = enter && by ? { role: role(by), name: name(by) } : form && (enter || by) ? formOf(form) : null;
    const { region, lines, complete } = contextOf(around, form);
    // The controls it submits, whole: the native ones its form owns and any
    // custom field drawn in it; else both in the part of the page it is in.
    // Links are none, so a rotating ad is not bound.
    const controls = fields ? [
      ...(native || region.querySelectorAll(NATIVE)),
      ...[...(form || region).querySelectorAll(INTERACTIVE)].filter((f) => !f.matches(NATIVE) && isField(f)),
    ] : [];
    const shown = controls.filter((f) => rendered(f) && (isField(f) || f.localName === 'select') && !f.matches(':disabled'));
    const to = form && destination(form, by);
    // Unknown form-associated elements, hidden values, named submitters and
    // clipped labels or names cannot authorize a standing action: the judge would not
    // see all that is submitted.
    const clipped = (f) => fullName(f).length > MAX_TEXT || f.name?.length > MAX_TEXT;
    const reviewable = !shown.some(namedSecret) && (!form || [...Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, 'elements').get.call(form)]
      .every((f) => f.matches(':disabled, fieldset, output') || (f.matches(NATIVE) && (!f.name ||
        (isSubmit(f) ? f !== by : shown.includes(f) && !clipped(f) && !secret(f) && !filled.has(f)
          && !f.matches('input[type=checkbox],input[type=radio],input[type=file],[dirname]'))))));
    const named = actsOn?.role !== 'form' || formName(form).length <= MAX_TEXT;
    const elsewhere = (enter || by) && to && place(to) !== place(location) ? [{ label: 'submitted to', text: place(to) }] : [];
    // A GET form replaces its action's query with its fields; a POST sends it.
    const method = attrs(by, ['formmethod'])[0] ?? attrs(form, ['method'])[0];
    const unseen = method?.toLowerCase() === 'post' && to?.search && to.search !== location.search;
    return { complete: complete && reviewable && named && !unseen && !clipped(el) && rowText(el).length <= 160, nativeButton, uid: uid(el), element: { role: r, name: n, row, checked, expanded }, acts_on: actsOn, lines,
      region: uid(region), submitted: fields ? [...submitted(shown), ...elsewhere] : undefined,
      sent: fields ? sent(controls, form, by, el, to) : undefined, secret: secret(el) };
  };
  // Clicks the button itself if it still reads as last reviewed, in one task:
  // no frame, label or hover handler under a pointer can take the click.
  let last = null;
  const reviewed = (...args) => {
    const now = review(...args);
    last = { args, text: JSON.stringify(now) };
    return now;
  };
  const clickReviewed = () => {
    const [snap, index] = last.args;
    if (locate(snap, index).covered !== false) return false;
    if (JSON.stringify(review(...last.args)) !== last.text) return false;
    HTMLElement.prototype.click.call(element(snap, index));
    return true;
  };

  // --- What a plan's decision sees ----------------------------------------
  // What was written into this document since a step began: `mark(step)`
  // starts the count, and every element text was put into after it (added,
  // or set again, even to the same text) is kept until the next mark.
  let marked = null;
  const written = new Set();
  const note = (records) => {
    for (const record of records) {
      if (record.type === 'characterData') {
        if (record.target.parentElement) written.add(record.target.parentElement);
      } else {
        for (const added of record.addedNodes) {
          const el = added.nodeType === 1 ? added : added.parentElement;
          if (el) written.add(el);
        }
      }
    }
  };
  let watcher = null;
  const mark = (step) => {
    if (!watcher) {
      watcher = new MutationObserver(note);
      watcher.observe(document, { subtree: true, childList: true, characterData: true });
    }
    watcher.takeRecords();
    marked = step;
    written.clear();
  };

  // The lines of text on screen now, top to bottom: the text of each block
  // (a paragraph, a list item, a cell) that shows in the viewport, one line
  // per block, so "Total: $13.74" stays one line though its parts are
  // separate elements. With `step`, also whether each line was written
  // since that step began (`fresh`): all of them on a document the step
  // did not begin on; none when `begin` starts the step here.
  const SKIP_TEXT = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'OPTION', 'TEXTAREA', 'SELECT']);
  const screenView = (max, step, begin) => {
    if (step != null && begin) mark(step);
    if (watcher) note(watcher.takeRecords());
    const other = step != null && marked !== step;
    const blocks = new Map();
    const blockOf = (el) => {
      if (blocks.has(el)) return blocks.get(el);
      const display = getComputedStyle(el).display;
      const found = (display.startsWith('inline') || display === 'contents') && el.parentElement
        ? blockOf(el.parentElement) : el;
      blocks.set(el, found);
      return found;
    };
    const lines = [];
    const fresh = [];
    let block = null;
    let line = '';
    let rewritten = false;
    const push = () => {
      const text = clean(line, 160);
      if (text && lines[lines.length - 1] !== text) {
        lines.push(text);
        fresh.push(other || rewritten);
      } else if (text && rewritten) {
        fresh[fresh.length - 1] = true;
      }
      line = '';
      rewritten = false;
    };
    const root = document.body || document.documentElement;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node && lines.length < max; node = walker.nextNode()) {
      const parent = node.parentElement;
      if (!parent || SKIP_TEXT.has(parent.tagName) || !node.textContent.trim() || !rendered(parent)) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      const rect = range.getBoundingClientRect();
      if ((rect.width === 0 && rect.height === 0) || rect.bottom < 0 || rect.top > innerHeight) continue;
      const at = blockOf(parent);
      if (at !== block) { push(); block = at; }
      line += ' ' + node.textContent;
      if (step != null && !other && written.size && [...written].some((el) => el.contains(node))) rewritten = true;
    }
    push();
    return { lines: lines.slice(0, max), fresh: fresh.slice(0, max) };
  };

  // For each element of snapshot `snap`: what kind of input it takes, a
  // dropdown's options, its form (an index into the document's forms) and
  // whether something else, such as a modal or a banner, covers it so a
  // click could not reach it now. Off-screen elements are never covered:
  // a click scrolls them into view first. A link that wraps onto several
  // lines is tried at the middle of each line, not of the box around them,
  // which may fall between its lines.
  const viewOf = (snap) => (snaps.get(snap) || []).map(view);
  const view = (el) => {
    if (!el.isConnected) return { gone: true };
    const item = {
      kind: el.localName === 'select' ? 'select' : fileInput(el) ? 'file' : textLike(el) ? 'text' : 'other',
    };
    if (el.localName === 'select') item.options = [...el.options].slice(0, 50).map((o) => clean(o.label, 80));
    const form = el.form || el.closest('form');
    if (form) item.form = [...document.forms].indexOf(form);
    if (covered(el)) item.covered = true;
    return item;
  };

  const scroll = () => ({
    y: Math.round(scrollY),
    max: Math.max(0, Math.round(document.documentElement.scrollHeight - innerHeight)),
  });

  // Whether this frame shows a password field: a two-page login's second page.
  const passwordShown = () => [...document.querySelectorAll('input[type=password]')].some(rendered);

  // What an instruction step stops at, or offers to sign in on: a CAPTCHA's
  // frame with a size, as the middle of its viewport (whether the pages
  // around it let it show is the caller's to check: a payment form loads
  // invisible ones that never show a challenge), and a password field.
  const CAPTCHA = /\/recaptcha\/|hcaptcha\.com|challenges\.cloudflare\.com/;
  const wall = () => ({
    password: passwordShown(),
    captcha: CAPTCHA.test(location.href) && innerWidth > 0 && innerHeight > 0
      ? { x: innerWidth / 2, y: innerHeight / 2 } : null,
  });

  globalThis.__latch = {
    fields,
    screenView,
    viewOf,
    scroll,
    review: reviewed,
    clickReviewed,
    wall,
    read,
    locate,
    elementAt: (snap, index) => element(snap, index),
    isFileInput: (snap, index) => { const el = element(snap, index); return el ? fileInput(el) : null; },
    describeAt: (snap, index) => { const el = element(snap, index); return el ? describe(el) : null; },
    // Whether the element now has the focus: a hidden or disabled one
    // cannot take it, and a key would go to whatever had it before.
    focus: (snap, index) => {
      const el = element(snap, index);
      if (!el) return null;
      el.focus();
      return focused(el);
    },
    hasFocus: (snap, index) => {
      const el = element(snap, index);
      return el && focused(el);
    },
    // Sets a text field's value as input from the page's own scripts
    // would, without the focus, and answers what it then holds.
    setText: (snap, index, value, keysRefused) => {
      const el = element(snap, index);
      if (!el) return null;
      // Where the engine refused the keys, a secret is never handed to the
      // page's own script.
      if (keysRefused && (secret(el) || markedSecret(el))) return { secret: true };
      if (value === null) return {};
      // A read-only field, or one whose limit the value passes (one box of
      // a split code), is left as it was.
      if (el.readOnly || (el.maxLength >= 0 && value.length > el.maxLength)) return current(el);
      // A value the field would sanitize away (text in a number field)
      // would clear it: tried first on a detached copy.
      const probe = el.cloneNode();
      probe.value = value;
      if (probe.value !== value) return current(el);
      setValue(el, value);
      return current(el);
    },
    // What a field holds now, as typing left it, and whether it still has
    // the focus (a page can move it on, to the next box of a split code).
    typedInto: (snap, index) => {
      const el = element(snap, index);
      return el ? { value: current(el), focused: el.getRootNode().activeElement === el } : null;
    },
    selected: (snap, index) => { const el = element(snap, index); return el ? [...el.selectedOptions].map((o) => o.label) : null; },
    text: (max) => {
      const body = document.body ? document.body.innerText : '';
      return { text: body.length > max ? body.slice(0, max) : body, truncated: body.length > max };
    },
    controls,
    stageMark,
    signInShown,
    marks,
    seen,
    fillTarget,
    fill,
    typeStart,
    typeKey,
    typeEnd,
    holding,
    clearFilled,
    blankFilled,
    stillBlank,
  };
})();
