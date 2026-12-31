const text = {
  zh: {
    start: '快速开始', road: '路线图', preview: '正式版',
    headline: '人和 AI 共用的远程控制台。',
    summary: '从 Mac 控制 Windows，也可以从 Windows 控制 Mac。画面和键鼠操作在设备间直传。单独配对 Windows 调试后，还能通过 MCP 把任务交给 AI。',
    notice: '中文界面 · Mac 未公证 · Windows 未签名',
    pair: '通过 ID 连接', host: '解压后运行 device-desk.exe。除非已暂停接入，打开应用后会自动上线。',
    mac: '解压后打开 OmniHand.app。要让对方控制 Mac，请先授予屏幕录制和辅助功能权限。',
    first: '从任一端发起连接', window: '点「通过 ID 连接」，输入对方的 9 位 ID 和密码。密码正确即可控制。要阻止重连，请暂停接入或更换密码。',
    agent: '让 AI 参与', instruction: '先在 Windows「调试配置」中完成调试配对。然后在 Mac 上点「复制 MCP 配置」，粘贴到支持 stdio MCP 的 AI 客户端。可以先试一个只读任务。',
    prompt: '“看看测试机的 GPU 占用，把最新的几行共享日志发给我。”', guide: '查看使用手册 ↗',
    goal: '每台设备只装一个 OmniHand。', next: '我们将继续改进跨网直连的稳定性，让人和 AI 能交接控制权，并在应用内完成文件传输配置。',
    plan: '查看路线图和验收场景 ↗', releases: '版本下载', security: '安全说明'
  },
  ja: {
    start: '使い方', road: 'ロードマップ', preview: '正式版',
    headline: '人と AI が一緒に使えるリモート操作ツール。',
    summary: 'Mac と Windows のどちらからも相手を操作できます。映像と入力は端末間で直接送信します。デバッグ用のペアリングで MCP も利用できます。',
    notice: '中国語 UI · Mac は未公証 · Windows は未署名',
    pair: 'ID で接続', host: '展開した device-desk.exe を起動します。接続を一時停止していなければ自動でオンラインになります。',
    mac: 'OmniHand.app を開きます。Mac を操作してもらう場合は、画面収録とアクセシビリティを許可します。',
    first: 'どちらからでも接続', window: '「通过 ID 连接」で相手の 9 桁の ID とパスワードを入力します。認証後はすぐに操作できます。再接続を防ぐには、接続を一時停止するかパスワードを変更します。',
    agent: 'AI と連携する', instruction: 'Windows の「调试配置」でデバッグ用のペアリングを済ませます。Mac で「复制 MCP 配置」を押し、stdio MCP 対応の AI クライアントに追加します。',
    prompt: '「テスト PC の GPU 使用率と共有ログの最新の数行を見せてください。」', guide: '日本語ガイド ↗',
    goal: '各端末に OmniHand を一つだけ。', next: 'ネットワーク間の接続を安定させ、人と AI の操作の引き継ぎやファイル転送の設定をアプリ内で行えるようにします。',
    plan: '詳細を見る（英語）↗', releases: 'リリース', security: 'セキュリティ'
  }
};
const fields = [...document.querySelectorAll('[data-i]')];
text.en = Object.fromEntries(fields.map(el => [el.dataset.i, el.textContent]));
const selector = document.querySelector('#lang');
const base = 'https://github.com/tanyong-dev/OmniHand/blob/main/';
function render(lang) {
  selector.value = lang;
  document.documentElement.lang = lang === 'zh' ? 'zh-CN' : lang;
  fields.forEach(el => { el.textContent = text[lang][el.dataset.i]; });
  document.title = 'OmniHand · ' + text[lang].headline;
  document.querySelector('#manual').href = base + ({zh:'docs/guide.zh-CN.md',ja:'README.ja.md',en:'docs/mcp.md'})[lang];
  document.querySelector('#plan').href = base + (lang === 'zh' ? 'ROADMAP.zh-CN.md' : 'ROADMAP.md');
}
const url = new URL(location.href);
const preferred = url.searchParams.get('lang') || navigator.language.split('-')[0];
render(Object.hasOwn(text, preferred) ? preferred : 'en');
selector.addEventListener('change', () => {
  render(selector.value);
  const current = new URL(location.href);
  current.searchParams.set('lang', selector.value);
  history.replaceState(null, '', current);
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
    document.querySelector('.copy').animate([{opacity:.5},{opacity:1}], {duration:200});
  }
});
