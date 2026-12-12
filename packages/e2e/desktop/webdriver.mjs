// 아주 작은 W3C WebDriver 클라이언트 — 데스크톱 설치본 E2E(s8 Linux tauri-driver, 뒤에 s17 Windows)용.
//
// webdriverio 같은 의존을 더하지 않으려고(잠금 파일·공급망 표면) 필요한 명령만 fetch 로 직접 부른다.
// tauri-driver 는 W3C 표준만 말하므로 이 정도로 충분하다. 시험 전용이고 설치본에는 들어가지 않는다.

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecc';

export class WebDriver {
  /** @param {string} base 예: http://127.0.0.1:4444 */
  constructor(base) {
    this.base = base.replace(/\/$/, '');
    this.sessionId = null;
  }

  async #call(method, path, body) {
    const res = await fetch(`${this.base}${path}`, {
      method,
      headers: body === undefined ? {} : { 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    let json;
    try { json = JSON.parse(text); } catch { json = { value: text }; }
    if (!res.ok) {
      const v = json?.value ?? {};
      throw new Error(`webdriver ${method} ${path} → ${res.status} ${v.error ?? ''} ${v.message ?? text}`.slice(0, 600));
    }
    return json.value;
  }

  #s(path) {
    if (!this.sessionId) throw new Error('webdriver 세션이 없다');
    return `/session/${this.sessionId}${path}`;
  }

  /** @param {string} application 설치본 실행 파일의 절대 경로 */
  async start(application, args = []) {
    const v = await this.#call('POST', '/session', {
      capabilities: { alwaysMatch: { 'tauri:options': { application, args } } },
    });
    this.sessionId = v.sessionId;
    return v;
  }

  async quit() {
    if (!this.sessionId) return;
    try { await this.#call('DELETE', this.#s('')); } finally { this.sessionId = null; }
  }

  async find(css) {
    const v = await this.#call('POST', this.#s('/element'), { using: 'css selector', value: css });
    // W3C 키가 표준이지만 옛 JSONWire 키(ELEMENT)로 답하는 드라이버도 있다. 둘 다 없으면 조용히
    // undefined 를 돌려주지 말고 던진다 — 363c5cab CI 가 `/element/undefined/click` 404 로 멈췄다.
    const id = v?.[ELEMENT] ?? v?.ELEMENT;
    if (typeof id !== 'string' || !id) throw new Error(`find ${css}: 원소 id 없음 ${JSON.stringify(v)}`);
    return id;
  }

  /** css 가 보일 때까지 기다린다. 못 찾으면 마지막 오류와 함께 던진다. */
  async waitFor(css, timeoutMs = 30_000) {
    const until = Date.now() + timeoutMs;
    let last;
    for (;;) {
      try { return await this.find(css); } catch (e) { last = e; }
      if (Date.now() > until) throw new Error(`${timeoutMs}ms 안에 ${css} 를 못 찾음: ${last?.message ?? ''}`);
      await new Promise((r) => setTimeout(r, 500));
    }
  }

  async click(id) { await this.#call('POST', this.#s(`/element/${id}/click`), {}); }
  async clear(id) { await this.#call('POST', this.#s(`/element/${id}/clear`), {}); }
  async type(id, text) { await this.#call('POST', this.#s(`/element/${id}/value`), { text }); }
  async text(id) { return this.#call('GET', this.#s(`/element/${id}/text`)); }
  async exec(script, args = []) { return this.#call('POST', this.#s('/execute/sync'), { script, args }); }
  /** @returns {Promise<Buffer>} PNG */
  async screenshot() { return Buffer.from(await this.#call('GET', this.#s('/screenshot')), 'base64'); }
}
