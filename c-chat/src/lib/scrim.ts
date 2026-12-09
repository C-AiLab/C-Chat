// 点遮罩关掉一层浮层，但别把"拖选文字"当成一次点击。
//
// 一次拖选结束在卡片外面时，浏览器把 click 派发给按下与松开两个目标的公共
// 祖先 —— 也就是遮罩本身。于是"选一段话"变成了"关掉整个设置页"。
//
// 规则：按下的那一刻就必须按在遮罩上（不是卡片里的任何东西），松手时也确实
// 落在遮罩上，且没有正在生效的文字选区，才算一次关闭。

import { useRef } from 'react';
import type { MouseEvent } from 'react';

export function useScrimClose(close: () => void) {
  /** 这次按下是不是发生在遮罩本身上。拖选时它是 false，松手在哪都不关。 */
  const armed = useRef(false);

  const onMouseDown = (e: MouseEvent<HTMLElement>) => {
    armed.current = e.target === e.currentTarget;
  };

  const onClick = (e: MouseEvent<HTMLElement>) => {
    if (!armed.current) return;
    armed.current = false;
    // 选着字的时候不关：有人只是想复制一段 peer id。
    if ((window.getSelection()?.toString() ?? '').trim()) return;
    if (e.target !== e.currentTarget) return;
    close();
  };

  return { onMouseDown, onClick };
}
