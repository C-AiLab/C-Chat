/* 冒烟测试：游戏内 C-Chat 好友 Tab（0.2.0 新 UI）
 *
 * file:// 加载 dist/index.html，注入伪造的 cchat 环境（CCHAT 桥 stub、
 * CC 好友数据），切到联机大厅好友页，断言：
 *   1. 「我的 ID」卡片 + 复制按钮渲染
 *   2. 添加好友输入框渲染
 *   3. 收到的申请（接受/拒绝）、等待确认（撤回）、好友列表（邀请/私信/删除）
 *   4. 点「接受」→ NET.cchatFriendRespond → CCHAT.friendRespond stub 被调用
 *   5. 控制台无错误
 */
const { chromium } = require('playwright');

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  const errors = [];
  page.on('pageerror', e => errors.push('pageerror: ' + e.message));
  page.on('console', m => { if (m.type() === 'error') errors.push('console: ' + m.text()); });

  await page.goto('file:///home/z/my-project/c-chat/plugins/cc-game-demo/dist/index.html');
  await page.waitForTimeout(1200); // 等 window load + 初始渲染

  // 注入伪造 cchat 环境（真实脚本已加载；桥在 file:// 下本就探活失败，
  // 这里手动置为 ok 并填充数据，模拟接管态）
  await page.evaluate(() => {
    const PID = 'a1b2c3d4e5f60718293a4b5c6d7e8f9a0b1c2d3e4f5061728394a5b6c7d8e9f0';
    CCHAT.ok = true;
    CCHAT.ctx = { ext_id: 'cc.game.demo', peer_id: PID, username: '干员甲' };
    CCHAT.friends = () => Promise.resolve({
      friends: [
        { peer_id: 'ff01', username: '干员乙', online: true },
        { peer_id: 'ff02', username: '干员丙', online: false },
      ],
      incoming: [{ peer_id: 'ee01', username: '干员丁', online: true }],
      outgoing: [{ peer_id: 'dd01', username: '', online: false }],
    });
    CCHAT.friendAdd = pid => { window.__addCalls = (window.__addCalls || []).concat([pid]); return Promise.resolve({ ok: true }); };
    CCHAT.friendRespond = (pid, acc) => { window.__respCalls = (window.__respCalls || []).concat([[pid, acc]]); return Promise.resolve({ ok: true, safety_code: '123-456' }); };
    CCHAT.friendRemove = pid => { window.__rmCalls = (window.__rmCalls || []).concat([pid]); return Promise.resolve({ ok: true }); };
    NET.engine = 'cchat'; NET.mode = 'cchat'; NET.logged = true; NET.user = '干员甲';
    CC.friends = [{ peer_id: 'ff01', username: '干员乙', online: true }, { peer_id: 'ff02', username: '干员丙', online: false }];
    CC.incoming = [{ peer_id: 'ee01', username: '干员丁', online: true }];
    CC.outgoing = [{ peer_id: 'dd01', username: '', online: false }];
    CC.nameOf = new Map([['ff01', '干员乙'], ['ff02', '干员丙'], ['ee01', '干员丁'], ['dd01', 'dd01']]);
    showLobby();
    lobbyTab = 'friends';
    renderLobby();
  });

  const r = {};
  r.myIdCard = await page.locator('#lobbyMain', { hasText: '我的 ID' }).count();
  r.copyBtn = await page.getByText('复制', { exact: true }).count();
  r.addInput = await page.getByPlaceholder('粘贴对方 C-Chat ID 添加好友').count();
  r.addBtn = await page.getByText('添加好友', { exact: true }).count();
  r.incomingRow = await page.locator('#lobbyMain', { hasText: '干员丁' }).count();
  r.acceptBtn = await page.getByText('接受', { exact: true }).count();
  r.rejectBtn = await page.getByText('拒绝', { exact: true }).count();
  r.recallBtn = await page.getByText('撤回', { exact: true }).count();
  r.friendB = await page.locator('#lobbyMain', { hasText: '干员乙' }).count();
  r.inviteBtn = await page.getByText('邀请', { exact: true }).count();
  r.pmBtn = await page.getByText('私信', { exact: true }).count();
  r.delBtn = await page.getByText('删除', { exact: true }).count();
  r.delConfirm = await page.getByText('确认?', { exact: true }).count();

  // 点「接受」→ 走 NET.cchatFriendRespond → CCHAT.friendRespond stub
  await page.getByText('接受', { exact: true }).first().click();
  await page.waitForTimeout(300);
  r.respCalls = await page.evaluate(() => window.__respCalls || []);
  r.toastText = await page.evaluate(() => {
    const c = el('toasts'); const t = c && c.lastElementChild;
    return t ? t.textContent : null;
  });

  // 添加好友输入 → Enter → friendAdd stub
  await page.getByPlaceholder('粘贴对方 C-Chat ID 添加好友').fill('  aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899  ');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(200);
  r.addCalls = await page.evaluate(() => (window.__addCalls || []).map(s => s.length));

  await page.screenshot({ path: '/tmp/render/friends-tab.png', clip: { x: 0, y: 0, width: 1280, height: 800 } });
  r.errors = errors;

  const fail = [];
  const expect = (cond, name) => { if (!cond) fail.push(name); };
  expect(r.myIdCard === 1, 'myIdCard');
  expect(r.copyBtn >= 1, 'copyBtn');
  expect(r.addInput === 1, 'addInput');
  expect(r.addBtn === 1, 'addBtn');
  expect(r.incomingRow >= 1, 'incomingRow');
  expect(r.acceptBtn === 1 && r.rejectBtn === 1, 'acceptRejectBtns');
  expect(r.recallBtn === 1, 'recallBtn');
  expect(r.friendB >= 1, 'friendB');
  expect(r.inviteBtn === 1, 'inviteBtn');
  expect(r.pmBtn >= 1, 'pmBtn');
  expect(r.delBtn >= 1, 'delBtn');
  expect(r.delConfirm === 0, 'delNotArmedYet');
  expect(r.respCalls.length === 1 && r.respCalls[0][0] === 'ee01' && r.respCalls[0][1] === true, 'respondViaStub');
  expect(r.toastText && r.toastText.includes('123-456'), 'safetyCodeToast');
  expect(r.addCalls.length === 1 && r.addCalls[0] === 64, 'addTrimmedTo64');

  console.log(JSON.stringify(r, null, 1));
  console.log(fail.length ? 'SMOKE FAIL: ' + fail.join(', ') : 'SMOKE PASS');
  if (errors.length) console.log('PAGE ERRORS:\n' + errors.join('\n'));
  await browser.close();
  process.exit(fail.length || errors.length ? 1 : 0);
})();
