python3 - <<'PY'
import zipfile
with zipfile.ZipFile("cc.example.hello-0.1.0.ccplugin", "w", zipfile.ZIP_DEFLATED) as z:
    z.write("plugin.json"); z.write("main.wasm")
PY
