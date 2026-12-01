#!/bin/bash
# 击倒/救援机制全链路实测 v2（修正 peer id 64 位 / JSON 引号 / 房间重建 / 清场人机）
cd /home/z/my-project/scripts
node mock-cc-host.js > /tmp/mock-host.log 2>&1 &
HOSTPID=$!
cleanup() { kill $HOSTPID 2>/dev/null; }
trap cleanup EXIT
sleep 1.5

AB="agent-browser"
PA=$(printf 'a%.0s' $(seq 1 64))   # 64 位 hex，与 mock 宿主一致
PB=$(printf 'b%.0s' $(seq 1 64))
# eval 输出去掉 JSON 外层引号
stripc() { sed 's/^"//; s/"$//'; }
evA() { $AB --session A eval "$1" 2>&1 | tail -1 | stripc; }
evB() { $AB --session B eval "$1" 2>&1 | tail -1 | stripc; }
evC() { $AB --session C eval "$1" 2>&1 | tail -1 | stripc; }
PASS=0; FAIL=0
ok()  { echo "  PASS: $1"; PASS=$((PASS+1)); }
bad() { echo "  FAIL: $1"; FAIL=$((FAIL+1)); }
assert_eq() { [ "$2" = "$3" ] && ok "$1 ($2)" || bad "$1 (got '$2' want '$3')"; }
# 对局内清场人机（防 AI 干扰救援读条）：主机侧击杀全部 ai
killai() { evA "G.soldiers.forEach(s => { if (s.team === 'ai') s.dead = true; }); 'ai-cleared'"; evB "G.soldiers.forEach(s => { if (s.team === 'ai' && s.netId >= 0) s.dead = true; }); 'ai-cleared-b'"; }

echo "=== [1] 打开双页（张三/李四）==="
$AB --session A open "http://ccext.localhost:4319/cc.game.demo/?as=a" >/dev/null
sleep 3
$AB --session B open "http://ccext.localhost:4319/cc.game.demo/?as=b" >/dev/null
sleep 3
echo "A: $(evA "SCREEN+'/'+NET.user")  B: $(evB "SCREEN+'/'+NET.user")"

echo "=== [2] 好友建立（真实 friend_add/respond 链路）==="
evA "NET.cchatFriendAdd('$PB'); 'sent'" >/dev/null
sleep 1
evB "NET.cchatFriendRespond('$PA', true); 'ok'" >/dev/null
sleep 1.5
evA "cchatPullFriends(); 'pulled'" >/dev/null; evB "cchatPullFriends(); 'pulled'" >/dev/null
sleep 1
assert_eq "A 好友含李四" "$(evA "CC.friends.some(f=>f.username==='李四')")" "true"
assert_eq "B 好友含张三" "$(evB "CC.friends.some(f=>f.username==='张三')")" "true"

echo "=== [3] 建房 + 卡片按钮加入（张三 host）==="
evA "NET.wsSend({t:'room_create', name:'救援实测', mode:'hazard', map:'dam'}); 'sent'" >/dev/null
sleep 1.2
RID=$(evA "NET.room ? NET.room.id : 'none'")
echo "  room id: $RID"
evB "NET.cchatHandleAction({id:'join_squad', chat_id:'$PA', content: JSON.stringify({card:{rid:'$RID', host:'张三'}})}); 'join'" >/dev/null
sleep 1.8
assert_eq "房间人数=2" "$(evA "NET.room.players.length")" "2"
assert_eq "B 在房" "$(evB "NET.room ? NET.room.players.map(p=>p.name).join(',') : 'null'")" "张三,李四"

echo "=== [4] 开局（B=红狼：测普通救援）==="
evA "selectedOp='redwolf'; NET.sendOp(); 'ok'" >/dev/null
evB "selectedOp='redwolf'; NET.sendOp(); 'ok'" >/dev/null
sleep 0.6
evA "NET.wsSend({t:'room_start'}); 'go'" >/dev/null
sleep 3
assert_eq "A 进对局" "$(evA "SCREEN")" "play"
assert_eq "B 进对局" "$(evB "SCREEN")" "play"
killai >/dev/null

echo "=== [5] 击倒张三（本地伤害 -> 倒地 + p_down 同步）==="
evA "damageSoldier(G.player, 999, {name:'人机-1'}); G.player.downed" >/dev/null
sleep 0.8
assert_eq "A downed" "$(evA "G.player.downed")" "true"
POOL=$(evA "Math.round(G.player.hp)")
[ "$POOL" -ge 97 ] && [ "$POOL" -le 100 ] && ok "A 血池~100 ($POOL)" || bad "A 血池异常 ($POOL)"
assert_eq "A 倒地禁交互(F无效)" "$(evA "interact(); G.player.downed")" "true"
sleep 1
assert_eq "B 镜像倒地/血池" "$(evB "(()=>{const s=G.soldiers.find(x=>x.netRemote); return s ? s.downed+'/'+Math.round(s.hp) : 'no-mirror'})()")" "true/100"

echo "=== [6] 李四救援（F -> 3s -> p_revive -> 倒地端结算 10%+损10%）==="
evB "(()=>{const s=G.soldiers.find(x=>x.netRemote); G.player.x=s.x+30; G.player.y=s.y+18; return 'tp'})()" >/dev/null
sleep 1.2
evB "window.dispatchEvent(new KeyboardEvent('keydown',{key:'f',code:'KeyF',keyCode:70,which:70,bubbles:true})); 'F'" >/dev/null
sleep 0.6
assert_eq "B 建立救援读条" "$(evB "G.revive ? 'yes/'+G.revive.tgt.name : 'no'")" "yes/张三"
sleep 3.6
assert_eq "A 普通救援=回10%/损10%最大" "$(evA "G.player.downed+'/'+Math.round(G.player.hp)+'/'+G.player.maxHp")" "false/9/90"
assert_eq "B 镜像恢复(9/90)" "$(evB "(()=>{const s=G.soldiers.find(x=>x.netRemote); return s.downed+'/'+Math.round(s.hp)+'/'+s.maxHp})()")" "false/9/90"

echo "=== [7] 再次击倒 -> 失血阵亡（池干 -> 真死 -> endMatch -> p_dead）==="
evA "damageSoldier(G.player, 999, {name:'人机-1'}); G.player.downed" >/dev/null
sleep 0.4
evA "G.player.hp = 1.2; 'hurry'" >/dev/null
sleep 2.5
assert_eq "A 失血阵亡" "$(evA "G.player.dead")" "true"
assert_eq "A 结算画面" "$(evA "SCREEN")" "result"
assert_eq "B 镜像阵亡" "$(evB "(()=>{const s=G.soldiers.find(x=>x.netRemote); return s.dead})()")" "true"

echo "=== [8] 重开（重建房间，B=罗伊医疗兵：测 30% 无损救援）==="
evA "(()=>{const b=document.querySelector('#btnResMenu'); if(b) b.click(); return 'back'})()" >/dev/null
evB "endMatch(false,'测试重开'); if(SCREEN!=='result') showResult(); 'done'" >/dev/null
sleep 1.5
evB "(()=>{const b=document.querySelector('#btnResMenu'); if(b) b.click(); return 'back'})()" >/dev/null
sleep 2
evA "NET.wsSend({t:'room_create', name:'医疗兵实测', mode:'hazard', map:'dam'}); 'sent'" >/dev/null
sleep 1.2
RID2=$(evA "NET.room ? NET.room.id : 'none'")
echo "  room2 id: $RID2"
evB "NET.cchatHandleAction({id:'join_squad', chat_id:'$PA', content: JSON.stringify({card:{rid:'$RID2', host:'张三'}})}); 'join'" >/dev/null
sleep 1.8
assert_eq "房间2人数=2" "$(evA "NET.room.players.length")" "2"
evB "selectedOp='roy'; NET.sendOp(); 'roy'" >/dev/null
sleep 0.8
evA "NET.wsSend({t:'room_start'}); 'go2'" >/dev/null
sleep 3
assert_eq "重开 A play" "$(evA "SCREEN")" "play"
assert_eq "重开 B play" "$(evB "SCREEN")" "play"
assert_eq "A 镜像李四=罗伊" "$(evA "G.soldiers.find(x=>x.netRemote).opId")" "roy"
killai >/dev/null
evA "damageSoldier(G.player, 999, {name:'人机-2'}); G.player.downed" >/dev/null
sleep 1.5
evB "(()=>{const s=G.soldiers.find(x=>x.netRemote); G.player.x=s.x+26; G.player.y=s.y-20; return 'tp2'})()" >/dev/null
sleep 1.2
evB "window.dispatchEvent(new KeyboardEvent('keydown',{key:'f',code:'KeyF',keyCode:70,which:70,bubbles:true})); 'F'" >/dev/null
sleep 0.6
assert_eq "B(医疗兵)建立读条" "$(evB "G.revive ? 'yes/'+G.revive.tgt.name : 'no'")" "yes/张三"
sleep 3.8
assert_eq "A 医疗兵救援=回30%/无损" "$(evA "G.player.downed+'/'+Math.round(G.player.hp)+'/'+G.player.maxHp")" "false/30/100"

echo "=== [9] 单机：倒地爬行 + 失血致死闭环 ===="
$AB --session C open "http://ccext.localhost:4319/cc.game.demo/?as=a" >/dev/null
sleep 4
evC "startMatch('hazard','redwolf','dam', null); 'solo'" >/dev/null
sleep 1.5
evC "G.soldiers.forEach(s => { if (s.team === 'ai') s.dead = true; }); 'clear'" >/dev/null
evC "damageSoldier(G.player, 999, {name:'人机-9'}); G.player.downed" >/dev/null
sleep 0.3
assert_eq "单机击倒" "$(evC "G.player.downed")" "true"
Y0=$(evC "Math.round(G.player.y)")
evC "window.dispatchEvent(new KeyboardEvent('keydown',{key:'w',code:'KeyW',keyCode:87,which:87,bubbles:true})); 'w'" >/dev/null
sleep 1
evC "window.dispatchEvent(new KeyboardEvent('keyup',{key:'w',code:'KeyW',keyCode:87,which:87,bubbles:true})); 'w-up'" >/dev/null
Y1=$(evC "Math.round(G.player.y)")
[ "$Y1" -lt "$Y0" ] && ok "倒地爬行 WASD 生效 (y $Y0 -> $Y1)" || bad "倒地爬行未生效 (y $Y0 -> $Y1)"
evC "G.player.hp = 1.2; 'hurry'" >/dev/null
sleep 2.5
assert_eq "单机失血阵亡->结算" "$(evC "SCREEN")" "result"

echo ""
echo "=========== 结果: PASS=$PASS FAIL=$FAIL ==========="
