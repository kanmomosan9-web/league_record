import { byId, el } from "./dom";

export type ToastAction = { label: string; run: () => void };

export function toast(title: string, detail: string, kind: "success" | "error", actions: ToastAction[] = []): void {
    const close = el("button", { type: "button", class: "toast-close", "aria-label": "閉じる", text: "×" });
    const box = el("div", { class: `toast ${kind}`, role: "status" }, [
        el("span", { class: "toast-icon", text: kind === "success" ? "✓" : "!" }),
        el("div", { class: "toast-body" }, [
            el("strong", { text: title }),
            el("span", { class: "small", text: detail }),
            actions.length > 0
                ? el(
                      "div",
                      { class: "toast-actions" },
                      actions.map((action) => {
                          const button = el("button", { type: "button", class: "btn", text: action.label });
                          button.addEventListener("click", () => {
                              box.remove();
                              action.run();
                          });
                          return button;
                      }),
                  )
                : null,
        ]),
        close,
    ]);
    close.addEventListener("click", () => box.remove());
    byId("toasts").append(box);
    window.setTimeout(() => box.remove(), 10_000);
}
