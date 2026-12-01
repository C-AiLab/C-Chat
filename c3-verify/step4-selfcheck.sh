wasm-tools validate main.wasm          # 组件结构合法
wasm-tools component wit main.wasm     # 应看到 import cc:plugin/host@1.0.0
                                       # 与 export on-load/handle-event/on-action
