import type { CaptureTarget, CaptureTargets } from "./bindings";
import { byId, el } from "./dom";

const modal = () => byId("modal");
const box = () => byId("modal-box");

export function isOpen(): boolean {
    return !modal().hidden;
}

export function close(): void {
    modal().hidden = true;
    box().replaceChildren();
}

function open(children: Node[]): void {
    box().replaceChildren(...children);
    modal().hidden = false;
}

export function message(title: string, text: string): void {
    const ok = el("button", { type: "button", class: "btn primary", text: "OK" });
    ok.addEventListener("click", close);
    open([el("h2", { text: title }), el("p", { text }), el("div", { class: "modal-actions" }, [ok])]);
    ok.focus();
}

export function confirm(title: string, text: string, action: string, onConfirm: () => void): void {
    const cancel = el("button", { type: "button", class: "btn", text: "やめる" });
    const ok = el("button", { type: "button", class: "btn danger", text: action });
    cancel.addEventListener("click", close);
    ok.addEventListener("click", () => {
        close();
        onConfirm();
    });
    open([el("h2", { text: title }), el("p", { text }), el("div", { class: "modal-actions" }, [cancel, ok])]);
    cancel.focus();
}

export function pickTarget(targets: CaptureTargets, onPick: (target: CaptureTarget) => void): void {
    const option = (label: string, sub: string, target: CaptureTarget) => {
        const button = el("button", { type: "button", class: "target" }, [
            el("strong", { text: label }),
            el("span", { class: "muted small", text: sub }),
        ]);
        button.addEventListener("click", () => {
            close();
            onPick(target);
        });
        return button;
    };
    const cancel = el("button", { type: "button", class: "btn", text: "やめる" });
    cancel.addEventListener("click", close);
    const groups: HTMLElement[] = [];
    if (targets.gameRunning) {
        groups.push(
            el("div", { class: "target-group" }, [
                el("span", { class: "panel-title", text: "League of Legends" }),
                option("LoLの試合画面", "ゲームのウィンドウと音を録画します", { kind: "game" }),
            ]),
        );
    }
    groups.push(
        el("div", { class: "target-group" }, [
            el("span", { class: "panel-title", text: "画面全体" }),
            ...targets.monitors.map((monitor) =>
                option(
                    monitor.name,
                    `${monitor.width} × ${monitor.height}${monitor.primary ? "・メイン" : ""}`,
                    { kind: "monitor", id: monitor.id, name: monitor.name },
                ),
            ),
        ]),
    );
    if (targets.windows.length > 0) {
        groups.push(
            el("div", { class: "target-group" }, [
                el("span", { class: "panel-title", text: "ウィンドウ（ブラウザならその時に表示しているタブ）" }),
                ...targets.windows.map((window) =>
                    option(window.title, window.exe, { kind: "window", hwnd: window.hwnd, title: window.title }),
                ),
            ]),
        );
    }
    open([
        el("h2", { text: "何を録画しますか？" }),
        el("p", { class: "muted small", text: "画面全体やウィンドウを録画するときは、PCの音とマイクを録音します。" }),
        el("div", { class: "targets" }, groups),
        el("div", { class: "modal-actions" }, [cancel]),
    ]);
}

export function confirmDelete(name: string, askAgain: boolean, onConfirm: (dontAskAgain: boolean) => void): void {
    const checkbox = el("input", { type: "checkbox", id: "dont-ask" });
    const cancel = el("button", { type: "button", class: "btn", text: "やめる" });
    const remove = el("button", { type: "button", class: "btn danger", text: "ゴミ箱に移動" });
    cancel.addEventListener("click", close);
    remove.addEventListener("click", () => {
        close();
        onConfirm(checkbox.checked);
    });
    const nodes: (HTMLElement | null)[] = [
        el("h2", { text: "動画を削除しますか？" }),
        el("p", { text: `「${name}」をゴミ箱に移動します。ゴミ箱から元に戻せます。ハイライトやクリップは別の動画なので残ります。` }),
        askAgain ? el("label", { class: "check" }, [checkbox, "次からは確認しない"]) : null,
        el("div", { class: "modal-actions" }, [cancel, remove]),
    ];
    open(nodes.filter((node): node is HTMLElement => node !== null));
    cancel.focus();
}

const INVALID = /[\\/:*?"<>|]/;

export function rename(current: string, taken: string[], onRename: (name: string) => void): void {
    const input = el("input", { type: "text", value: current, "aria-label": "新しい名前" });
    const error = el("p", { class: "small loss-text" });
    const cancel = el("button", { type: "button", class: "btn", text: "やめる" });
    const save = el("button", { type: "button", class: "btn primary", text: "変更する" });
    const submit = () => {
        const name = input.value.trim();
        if (name.length === 0) {
            error.textContent = "名前を入力してください";
        } else if (INVALID.test(name)) {
            error.textContent = '\\ / : * ? " < > | は使えません';
        } else if (name !== current && taken.includes(name)) {
            error.textContent = "同じ名前の録画がすでにあります";
        } else {
            close();
            if (name !== current) onRename(name);
        }
    };
    cancel.addEventListener("click", close);
    save.addEventListener("click", submit);
    input.addEventListener("keydown", (event) => {
        if (event.key === "Enter") submit();
    });
    open([el("h2", { text: "名前を変更" }), input, error, el("div", { class: "modal-actions" }, [cancel, save])]);
    input.select();
}
