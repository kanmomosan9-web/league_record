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

export function confirmDelete(name: string, askAgain: boolean, onConfirm: (dontAskAgain: boolean) => void): void {
    const checkbox = el("input", { type: "checkbox", id: "dont-ask" });
    const cancel = el("button", { type: "button", class: "btn", text: "やめる" });
    const remove = el("button", { type: "button", class: "btn danger", text: "削除する" });
    cancel.addEventListener("click", close);
    remove.addEventListener("click", () => {
        close();
        onConfirm(checkbox.checked);
    });
    const nodes: (HTMLElement | null)[] = [
        el("h2", { text: "動画を削除しますか？" }),
        el("p", { text: `「${name}」を削除します。元には戻せません。ハイライトやクリップは別の動画なので、消さずに残ります。` }),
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
