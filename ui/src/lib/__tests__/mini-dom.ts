/**
 * Just enough DOM for react-dom to mount a component in a test (the repo has no jsdom): a tree of
 * nodes. Events are not dispatched; a test calls the element's own React handler (`propsOf`).
 */
class MiniNode {
  childNodes: MiniNode[] = [];
  parentNode: MiniNode | null = null;
  nodeValue: string | null = null;
  constructor(
    readonly nodeType: number,
    readonly nodeName: string,
  ) {}
  get ownerDocument(): MiniDocument {
    return miniDocument;
  }
  get firstChild(): MiniNode | null {
    return this.childNodes[0] ?? null;
  }
  get lastChild(): MiniNode | null {
    return this.childNodes.at(-1) ?? null;
  }
  get nextSibling(): MiniNode | null {
    const all = this.parentNode?.childNodes ?? [];
    return all[all.indexOf(this) + 1] ?? null;
  }
  get isConnected(): boolean {
    return true;
  }
  get textContent(): string {
    return this.nodeType === 3 ? (this.nodeValue ?? '') : this.childNodes.map((c) => c.textContent).join('');
  }
  set textContent(text: string) {
    this.childNodes = [];
    if (text) this.appendChild(miniDocument.createTextNode(text));
  }
  appendChild(child: MiniNode): MiniNode {
    return this.insertBefore(child, null);
  }
  insertBefore(child: MiniNode, before: MiniNode | null): MiniNode {
    child.parentNode?.removeChild(child);
    const at = before ? this.childNodes.indexOf(before) : -1;
    this.childNodes.splice(at < 0 ? this.childNodes.length : at, 0, child);
    child.parentNode = this;
    return child;
  }
  removeChild(child: MiniNode): MiniNode {
    this.childNodes = this.childNodes.filter((c) => c !== child);
    child.parentNode = null;
    return child;
  }
  contains(other: MiniNode | null): boolean {
    for (let n = other; n; n = n.parentNode) if (n === this) return true;
    return false;
  }
  addEventListener(): void {}
  removeEventListener(): void {}
}

export class MiniElement extends MiniNode {
  readonly namespaceURI = 'http://www.w3.org/1999/xhtml';
  readonly tagName: string;
  readonly attributes = new Map<string, string>();
  readonly style = { setProperty() {}, removeProperty() {} };
  constructor(tag: string) {
    super(1, tag.toUpperCase());
    this.tagName = tag.toUpperCase();
  }
  setAttribute(name: string, value: string): void {
    this.attributes.set(name, String(value));
  }
  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }
  removeAttribute(name: string): void {
    this.attributes.delete(name);
  }
  hasAttribute(name: string): boolean {
    return this.attributes.has(name);
  }
  getBoundingClientRect() {
    return { top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
  }
  querySelector(): null {
    return null;
  }
  querySelectorAll(): MiniElement[] {
    return [];
  }
  select() {}
  focus(): void {}
  scrollIntoView(): void {}
}

class MiniDocument extends MiniNode {
  readonly documentElement = new MiniElement('html');
  readonly body = new MiniElement('body');
  activeElement: MiniElement = this.body;
  hidden = false;
  constructor() {
    super(9, '#document');
  }
  get defaultView() {
    return globalThis;
  }
  createElement(tag: string): MiniElement {
    return new MiniElement(tag);
  }
  createElementNS(_ns: string, tag: string): MiniElement {
    return new MiniElement(tag);
  }
  createTextNode(text: string): MiniNode {
    const node = new MiniNode(3, '#text');
    node.nodeValue = text;
    return node;
  }
  createComment(text: string): MiniNode {
    const node = new MiniNode(8, '#comment');
    node.nodeValue = text;
    return node;
  }
  getElementById(): null {
    return null;
  }
  querySelector(): null {
    return null;
  }
}

const miniDocument = new MiniDocument();

class Observer {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

/** Put the mini DOM in place. Call it before react-dom/client is imported. */
export function installMiniDom(): void {
  Object.assign(globalThis, {
    document: miniDocument,
    window: globalThis,
    location: { hash: '#/', href: 'http://localhost/#/', pathname: '/' },
    history: { state: null, pushState() {}, replaceState() {} },
    HTMLElement: MiniElement,
    HTMLIFrameElement: class {},
    ResizeObserver: Observer,
    MutationObserver: Observer,
    matchMedia: () => ({ matches: true, addEventListener() {}, removeEventListener() {} }),
    requestAnimationFrame: (fn: () => void) => setTimeout(fn, 0),
    cancelAnimationFrame: (id: ReturnType<typeof setTimeout>) => clearTimeout(id),
    getComputedStyle: () => ({}),
    addEventListener() {},
    removeEventListener() {},
    IS_REACT_ACT_ENVIRONMENT: true,
  });
}

/** Every element under `root`, in page order. */
export function elementsIn(root: MiniElement): MiniElement[] {
  return root.childNodes.flatMap((c) => (c instanceof MiniElement ? [c, ...elementsIn(c)] : []));
}

/** The props React gave the element: its handlers and what it shows. */
export function propsOf(el: MiniElement): Record<string, unknown> {
  const key = Object.keys(el).find((k) => k.startsWith('__reactProps$'));
  return key ? (el as unknown as Record<string, Record<string, unknown>>)[key] : {};
}
