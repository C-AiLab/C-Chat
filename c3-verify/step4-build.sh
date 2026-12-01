cd hello
cargo build --release --target wasm32-unknown-unknown

# core wasm → component（必须：宿主装载的是 Component Model 组件）
wasm-tools component new \
  target/wasm32-unknown-unknown/release/cc_example_hello.wasm \
  -o main.wasm

# .ccplugin = 扁平 zip：plugin.json + main.wasm 在压缩包根
zip -X cc.example.hello-0.1.0.ccplugin plugin.json main.wasm
