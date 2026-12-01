#!/usr/bin/env python3
"""为网关下载上限做小体积打包：
1) c-chat-win64-19b908a.tar.xz —— BCJ+LZMA2 单文件全量包（约 7.6-7.8MB）
2) c-chat-exe-{1..4}of4.zip —— main.exe 四分卷，每卷 <4MB，copy /b 合并
全部产物做哈希回验，失败即抛错退出非 0。
"""
import hashlib, io, lzma, os, shutil, tarfile, zipfile, sys

SRC = "/home/z/my-project/download"
FILES = ["main.exe", "cc.game.demo-0.3.0.ccext", "SHA256SUMS.txt"]
EXE_SHA = "2f3c9b587e394731733cc465f04e7d5fa4476feb5c96464837d2b8e38097ae47"
OUT = SRC


def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


# ---- 1. tar.xz（BCJ x86 + LZMA2 preset 9e）----
buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w") as tf:
    for n in FILES:
        tf.add(os.path.join(SRC, n), arcname=n)
raw = buf.getvalue()

filters = [
    {"id": lzma.FILTER_X86},
    {"id": lzma.FILTER_LZMA2, "preset": 9 | lzma.PRESET_EXTREME},
]
comp = lzma.LZMACompressor(format=lzma.FORMAT_XZ, filters=filters)
xzdata = comp.compress(raw) + comp.flush()
tarxz = os.path.join(OUT, "c-chat-win64-19b908a.tar.xz")
with open(tarxz, "wb") as f:
    f.write(xzdata)
print(f"[tar.xz] {tarxz}  {len(xzdata):,} bytes ({len(xzdata)/1048576:.2f} MiB)")

# 回验：解压 → 比对 tar 字节 → 逐文件哈希
back = lzma.decompress(xzdata, format=lzma.FORMAT_XZ)
assert back == raw, "tar.xz roundtrip: tar bytes differ"
vt = "/tmp/verify_tar"
shutil.rmtree(vt, ignore_errors=True)
os.makedirs(vt)
with tarfile.open(fileobj=io.BytesIO(back)) as tf:
    tf.extractall(vt, filter="data")
sums = {}
for line in open(os.path.join(vt, "SHA256SUMS.txt")):
    h, n = line.split()
    sums[n] = h
for n, h in sums.items():
    got = sha256_file(os.path.join(vt, n))
    assert got == h, f"tar.xz roundtrip hash mismatch: {n} {got}"
    print(f"[tar.xz] roundtrip OK  {n}")

# ---- 2. main.exe 三分卷 zip ----
exe = open(os.path.join(SRC, "main.exe"), "rb").read()
assert hashlib.sha256(exe).hexdigest() == EXE_SHA, "main.exe hash changed"
N, chunk = 4, (len(exe) + 3) // 4
readme = (
    "C-Chat v0.9.0 win64 主程序分卷（共 4 个 zip，请全部下载）\r\n"
    "\r\n"
    "1. 把 4 个 zip 解压到同一个文件夹，得到 main.exe.part-aa / -ab / -ac / -ad\r\n"
    "2. 在该文件夹打开命令提示符（cmd），执行：\r\n"
    "   copy /b main.exe.part-aa+main.exe.part-ab+main.exe.part-ac+main.exe.part-ad main.exe\r\n"
    "3. 校验（可选）：certutil -hashfile main.exe SHA256\r\n"
    "   应为 2f3c9b587e394731733cc465f04e7d5fa4476feb5c96464837d2b8e38097ae47\r\n"
    "\r\n"
    "射击游戏扩展 cc.game.demo-0.3.0.ccext 单独提供，无需合并。\r\n"
).encode("utf-8")
sums_txt = open(os.path.join(SRC, "SHA256SUMS.txt"), "rb").read()

rejoined = b""
for i in range(N):
    part = exe[i * chunk:(i + 1) * chunk]
    rejoined += part
    suffix = "abcd"[i] * 2  # aa / ab / ac / ad
    zp = os.path.join(OUT, f"c-chat-exe-{i+1}of4.zip")
    with zipfile.ZipFile(zp, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        zf.writestr(f"main.exe.part-{suffix}", part)
        if i == 0:
            zf.writestr("合并说明.txt", readme)
        if i == N - 1:
            zf.writestr("SHA256SUMS.txt", sums_txt)
    size = os.path.getsize(zp)
    assert size < 4_000_000, f"{zp} too big: {size}"
    print(f"[part{i+1}] {os.path.basename(zp)}  {size:,} bytes ({size/1048576:.2f} MiB)")

assert rejoined == exe, "rejoin mismatch"
# 分卷 zip 自身完整性
for i in range(N):
    zp = os.path.join(OUT, f"c-chat-exe-{i+1}of4.zip")
    with zipfile.ZipFile(zp) as zf:
        assert zf.testzip() is None
print(f"[split] {N} zips OK, rejoin == original main.exe")

print("\nALL CHECKS PASSED")
