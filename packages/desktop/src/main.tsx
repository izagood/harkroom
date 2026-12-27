import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { markBoot } from './lib/bootTimings';
import App from './App';
import './index.css';
// 터미널 스타일도 **앱 시작 때** 싣는다. 새 창은 만들어질 때 메인 문서의 스타일을 한 번만 복제하므로
// (`lib/appWindows::adoptStyles`), 터미널을 처음 열 때 받으면 그 전에 뗀 창에는 영영 없다 — 캔버스가 겹치지 않고
// 아래로 쌓여 글자가 칸 밖으로 밀려났다. 글꼴 파일(woff2)은 그 글꼴을 쓰는 글자가 그려질 때 받는다.
import '@xterm/xterm/css/xterm.css';
import '@fontsource/nanum-gothic-coding/korean-400.css';
// 굵은 글씨도 싣는다 — 없으면 브라우저가 400 을 흉내 내 굵게 그리는데 webgl 에서는 굵기가 안 보였다(캡처).
import '@fontsource/nanum-gothic-coding/korean-700.css';

markBoot('boot');

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
