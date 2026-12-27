@file:OptIn(ExperimentalWasmJsInterop::class)

import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.json.*
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

@JsFun("() => typeof window.__TAURI_INTERNALS__?.invoke === 'function'")
external fun isDesktop(): Boolean

@JsFun("() => window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label || ''")
external fun currentWindowLabel(): String

@JsFun("""(cmd, argsJson, ok, fail) => {
    Promise.resolve().then(() => window.__TAURI_INTERNALS__.invoke(cmd, JSON.parse(argsJson)))
      .then(result => ok(JSON.stringify(result ?? null)), e => fail(String(e)));
}""")
private external fun invokeJs(cmd: String, argsJson: String, ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun asyncString(start: ((String) -> Unit, (String) -> Unit) -> Unit) =
    suspendCancellableCoroutine<String> { c ->
        start({ if (c.isActive) c.resume(it) }, { if (c.isActive) c.resumeWithException(IllegalStateException(it)) })
    }

suspend fun invoke(cmd: String, args: JsonObject = emptyObject): JsonElement {
    check(isDesktop())
    return Json.parseToJsonElement(asyncString { ok, fail -> invokeJs(cmd, args.toString(), ok, fail) })
}

@JsFun("""(ok, fail) => {
    const el = document.createElement('input');
    el.type='file'; el.accept='.yaml,.yml';
    el.oncancel=()=>ok('');
    el.onchange=async()=>{
        const f=el.files[0];
        if(!f) return ok('');
        if(!/\.ya?ml$/i.test(f.name) || f.size>8388608) return fail('请选择不超过 8 MB 的 YAML 文件');
        try { ok(JSON.stringify({name:f.name,yaml:await f.text()})); }
        catch { fail('无法读取文件'); }
    };
    el.click();
}""")
private external fun pickJs(ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun pickYaml(): JsonObject? {
    if (isDesktop()) {
        return invoke("pick_file", obj("kind" to JsonPrimitive("yaml"))) as? JsonObject
    }
    return asyncString(::pickJs).takeIf { it.isNotEmpty() }
        ?.let { Json.parseToJsonElement(it).jsonObject }
}

@JsFun("""(ok, fail) => {
    const el = document.createElement('input');
    el.type = 'file';
    el.accept = 'image/png,image/jpeg,image/webp,image/gif,image/bmp';
    el.oncancel = () => ok('');
    el.onchange = async () => {
        const f = el.files[0];
        if (!f) return ok('');
        if (f.size > 16777216) return fail('请选择不超过 16 MB 的图片');
        try {
            const url = URL.createObjectURL(f);
            const img = new Image();
            img.onload = () => {
                try {
                    const maxSide = 1600;
                    let w = img.naturalWidth || img.width;
                    let h = img.naturalHeight || img.height;
                    if (w > maxSide || h > maxSide) {
                        const r = Math.min(maxSide / w, maxSide / h);
                        w = Math.max(1, Math.round(w * r));
                        h = Math.max(1, Math.round(h * r));
                    }
                    const canvas = document.createElement('canvas');
                    canvas.width = w;
                    canvas.height = h;
                    const ctx = canvas.getContext('2d');
                    ctx.drawImage(img, 0, 0, w, h);
                    const dataUrl = canvas.toDataURL('image/jpeg', 0.86);
                    URL.revokeObjectURL(url);
                    const b64 = dataUrl.substring(dataUrl.indexOf(',') + 1);
                    ok(JSON.stringify({ name: f.name, base64: b64 }));
                } catch (e) {
                    URL.revokeObjectURL(url);
                    fail('图片处理失败');
                }
            };
            img.onerror = () => {
                URL.revokeObjectURL(url);
                fail('无法解析所选图片');
            };
            img.src = url;
        } catch {
            fail('无法读取图片文件');
        }
    };
    el.click();
}""")
private external fun pickImageJs(ok: (String) -> Unit, fail: (String) -> Unit)

@JsFun("""(dataUrl, name, ok, fail) => {
    const img = new Image();
    img.onload = () => {
        try {
            const maxSide = 1600;
            let w = img.naturalWidth || img.width;
            let h = img.naturalHeight || img.height;
            if (w > maxSide || h > maxSide) {
                const r = Math.min(maxSide / w, maxSide / h);
                w = Math.max(1, Math.round(w * r));
                h = Math.max(1, Math.round(h * r));
            }
            const canvas = document.createElement('canvas');
            canvas.width = w;
            canvas.height = h;
            const ctx = canvas.getContext('2d');
            ctx.drawImage(img, 0, 0, w, h);
            const outUrl = canvas.toDataURL('image/jpeg', 0.86);
            const b64 = outUrl.substring(outUrl.indexOf(',') + 1);
            ok(JSON.stringify({ name, base64: b64 }));
        } catch {
            fail('图片处理失败');
        }
    };
    img.onerror = () => fail('无法解析所选图片');
    img.src = dataUrl;
}""")
private external fun resizeDataUrlImageJs(dataUrl: String, name: String, ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun pickImage(): JsonObject? {
    if (isDesktop()) {
        val raw = invoke("pick_file", obj("kind" to JsonPrimitive("image"))) as? JsonObject ?: return null
        val name = raw.text("name")
        val mime = raw.text("mime").ifBlank { "image/jpeg" }
        val b64 = raw.text("base64")
        if (b64.isBlank()) return null
        val resized = asyncString { ok, fail -> resizeDataUrlImageJs("data:$mime;base64,$b64", name, ok, fail) }
        return Json.parseToJsonElement(resized).jsonObject
    }
    return asyncString(::pickImageJs).takeIf { it.isNotEmpty() }
        ?.let { Json.parseToJsonElement(it).jsonObject }
}

@JsFun("""(ok, fail) => {
    const el = document.createElement('input');
    el.type = 'file';
    el.accept = '.zip,.js,.mjs,.ts,.json,.yaml,.yml,.wasm';
    el.oncancel = () => ok('');
    el.onchange = () => {
        const f = el.files[0];
        if (!f) return ok('');
        if (f.size > 33554432) return fail('请选择不超过 32 MB 的插件文件');
        const reader = new FileReader();
        reader.onload = () => {
            const res = String(reader.result || '');
            const idx = res.indexOf(',');
            const base64 = idx >= 0 ? res.substring(idx + 1) : '';
            ok(JSON.stringify({ name: f.name, size: f.size, base64 }));
        };
        reader.onerror = () => fail('无法读取插件文件');
        reader.readAsDataURL(f);
    };
    el.click();
}""")
private external fun pickPluginJs(ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun pickPluginFile(): JsonObject? {
    if (isDesktop()) {
        return invoke("pick_file", obj("kind" to JsonPrimitive("plugin"))) as? JsonObject
    }
    return asyncString(::pickPluginJs).takeIf { it.isNotEmpty() }
        ?.let { Json.parseToJsonElement(it).jsonObject }
}

@JsFun("""(filename, content) => {
    const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(() => URL.revokeObjectURL(url), 1000);
}""")
external fun downloadTextFile(filename: String, content: String)

@JsFun("""(ok, fail) => {
    const el = document.createElement('input');
    el.type = 'file';
    el.accept = '.nova,.txt';
    el.oncancel = () => ok('');
    el.onchange = async () => {
        const f = el.files[0];
        if (!f) return ok('');
        if (f.size > 33554432) return fail('备份文件过大');
        try { ok(await f.text()); }
        catch { fail('无法读取备份文件'); }
    };
    el.click();
}""")
private external fun pickBackupJs(ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun pickBackupFile(): String {
    if (isDesktop()) {
        val raw = invoke("pick_file", obj("kind" to JsonPrimitive("backup"))) as? JsonObject ?: return ""
        return raw.text("text")
    }
    return asyncString(::pickBackupJs)
}

@JsFun("""(url, size, ok, fail) => {
    const img = new Image();
    img.crossOrigin = 'anonymous';
    img.onload = () => {
        try {
            const canvas = document.createElement('canvas');
            canvas.width = size;
            canvas.height = size;
            const ctx = canvas.getContext('2d');
            ctx.clearRect(0, 0, size, size);
            ctx.drawImage(img, 0, 0, size, size);
            const dataUrl = canvas.toDataURL('image/png');
            ok(dataUrl.substring(dataUrl.indexOf(',') + 1));
        } catch (e) {
            fail(String(e));
        }
    };
    img.onerror = () => fail('Failed to load SVG: ' + url);
    img.src = url;
}""")
private external fun loadSvgPngJs(url: String, size: Int, ok: (String) -> Unit, fail: (String) -> Unit)

suspend fun loadSvgPngBase64(url: String, size: Int = 128): String =
    asyncString { ok, fail -> loadSvgPngJs(url, size, ok, fail) }

@JsFun("""key => { try { return localStorage.getItem(key) || ''; } catch { return ''; } }""")
external fun readLocal(key: String): String

@JsFun("""(key,value) => { try { localStorage.setItem(key,value); return true; } catch { return false; } }""")
external fun writeLocal(key: String, value: String): Boolean

@JsFun("() => crypto.randomUUID()")
external fun newId(): String

@JsFun("() => Math.floor(Date.now() / 1000)")
external fun nowEpochSeconds(): Double

@JsFun("""sec => {
    if (!sec || sec <= 0) return '长期有效';
    const d = new Date(sec * 1000);
    const p = n => String(n).padStart(2, '0');
    return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate());
}""")
external fun formatDate(sec: Double): String

@JsFun("""sec => {
    if (!sec || sec <= 0) return '未更新';
    const diff = Math.max(1, Math.floor(Date.now() / 1000 - sec));
    if (diff < 60) return diff + '秒前';
    const mins = Math.floor(diff / 60);
    if (mins < 60) return mins + '分钟前';
    const hours = Math.floor(mins / 60);
    if (hours < 24) return hours + '小时前';
    const days = Math.floor(hours / 24);
    if (days <= 30) return days + '天前';
    return '大于30天';
}""")
external fun formatRelativeTime(sec: Double): String
