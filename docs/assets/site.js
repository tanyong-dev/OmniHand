const text = {
  zh: {
    start: '快速开始', road: '路线图', preview: '开发预览版',
    headline: '人和 AI 共用的远程控制台。',
    summary: '在同一局域网，从 Mac 操作 Windows 电脑。你可以实时查看画面、操作应用，也可以通过 MCP 把任务交给 AI。',
    notice: '中文界面 · Mac 未公证 · Windows 未签名',
    pair: '连接两台设备', host: '解压后运行 device-desk.exe，选择局域网地址，保留「审批授权」，点击「开启共享」。',
    mac: '解压后打开 OmniHand.app，添加 Windows 地址并点击「连接设备」。核对两端全部 8 组校验码，一致后再确认。',
    first: '选择窗口', window: '在「窗口」里看实时画面。选中应用后，点击「截图操作」获取新截图，再使用键鼠。整屏仅供查看。',
    agent: '让 AI 参与', instruction: '在 Mac 上点击「复制 MCP 配置」，粘贴到支持 stdio MCP 的 AI 客户端。保持控制台运行，试试这个只读任务：',
    prompt: '“看看测试机的 GPU 占用，把最新的几行共享日志发给我。”', guide: '查看使用手册 ↗',
    goal: '每台设备只装一个 OmniHand。', next: '接下来，我们计划支持在实时画面上直接操作键鼠、在人与 AI 之间交接控制权、跨网络连接，以及从 Windows 反向控制 Mac。',
    plan: '查看路线图和验收场景 ↗', releases: '版本下载', security: '安全说明'
  },
  ja: {
    start: '使い方', road: 'ロードマップ', preview: '開発プレビュー',
    headline: '人と AI が一緒に使えるリモート操作ツール。',
    summary: '同じ LAN 上の Windows PC を Mac から操作。ライブ映像を見ながらアプリを操作したり、MCP 経由で AI に作業を任せたりできます。',
    notice: '中国語 UI · Mac は未公証 · Windows は未署名',
    pair: '端末を接続', host: '展開後に device-desk.exe を起動し、LAN のアドレスを選びます。承認モードのまま「开启共享」を押します。',
    mac: '展開した OmniHand.app を開き、Windows のアドレスを追加して「连接设备」を押します。確認コード全 8 組の一致を確認してから承認します。',
    first: 'ウィンドウを選択', window: '「窗口」でライブ映像を確認します。アプリを選択し、「截图操作」で取得した新しい画像から操作します。デスクトップ全体は閲覧専用です。',
    agent: 'AI と連携する', instruction: 'Mac の「复制 MCP 配置」で設定をコピーし、stdio MCP 対応の AI クライアントに追加します。コンソールを開いたまま、まずは読み取りだけを依頼します。',
    prompt: '「テスト PC の GPU 使用率と共有ログの最新の数行を見せてください。」', guide: '日本語ガイド ↗',
    goal: '各端末に OmniHand を一つだけ。', next: 'ライブ映像上でのマウスやキーボード操作、人と AI の操作の引き継ぎ、外出先からの接続、Windows から Mac への操作を計画しています。',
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
