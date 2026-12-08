import { open } from "@tauri-apps/plugin-dialog";

import { commands, type Settings, type StdResolution, type TftStatus } from "./bindings";
import { byId, el } from "./dom";

const BROWSERS: [string, string][] = [
    ["brave.exe", "Brave"],
    ["chrome.exe", "Chrome"],
    ["msedge.exe", "Edge"],
    ["firefox.exe", "Firefox"],
];
const DISCORD = "discord.exe";

const RESOLUTIONS: [StdResolution | "", string][] = [
    ["", "ゲーム画面と同じ"],
    ["1920x1080p", "1080p"],
    ["1600x900p", "900p"],
    ["1280x720p", "720p"],
];

type Field = HTMLElement;

export class SettingsView {
    private settings: Settings | null = null;
    private saveTimer: number | undefined;
    private capturing: ((event: KeyboardEvent) => void) | null = null;

    public async show(): Promise<void> {
        this.settings = await commands.getSettings();
        this.render();
    }

    public isCapturing(): boolean {
        return this.capturing !== null;
    }

    public captureKey(event: KeyboardEvent): void {
        this.capturing?.(event);
    }

    private update(change: (settings: Settings) => void, rerender = false): void {
        if (!this.settings) return;
        change(this.settings);
        if (rerender) this.render();
        window.clearTimeout(this.saveTimer);
        const status = byId("settings-saved");
        status.textContent = "保存中…";
        this.saveTimer = window.setTimeout(async () => {
            if (!this.settings) return;
            try {
                await commands.setSettings(this.settings);
                status.textContent = "保存しました（録画の設定は次の試合から反映）";
            } catch (error) {
                status.textContent = `保存できませんでした: ${String(error)}`;
            }
        }, 300);
    }

    private render(): void {
        const settings = this.settings;
        if (!settings) return;
        byId("settings-form").replaceChildren(
            this.section("録画", this.recordingFields(settings)),
            this.section("音声", this.audioFields(settings)),
            this.section("ショートカットキー", this.hotkeyFields(settings)),
            this.section("ハイライト", this.highlightFields(settings)),
            this.section("容量と起動", this.storageFields(settings)),
            this.section("TFT", this.tftFields()),
        );
    }

    private tftFields(): HTMLElement[] {
        const result = el("div", { class: "tft-check muted small" });
        const button = el("button", { type: "button", class: "btn", text: "確認する" });
        let timer: number | undefined;
        const refresh = async (): Promise<void> => {
            const lines = tftLines(await commands.getTftStatus());
            result.replaceChildren(...lines.map((line) => el("div", { text: line })));
        };
        button.addEventListener("click", () => {
            void refresh();
            window.clearInterval(timer);
            let count = 0;
            timer = window.setInterval(() => {
                count += 1;
                if (count > 30 || !result.isConnected) {
                    window.clearInterval(timer);
                    return;
                }
                void refresh();
            }, 2000);
        });
        return [
            el("div", { class: "field" }, [
                this.label("TFTとの接続を確かめる", "TFTを起動した状態で押してください。試合が始まると自動で録画し、終わると止めます"),
                button,
            ]),
            result,
        ];
    }

    private section(title: string, fields: (Field | null)[]): HTMLElement {
        return el("section", { class: "section" }, [el("h2", { text: title }), ...fields]);
    }

    private label(text: string, hint?: string): HTMLElement {
        return el("span", {}, [text, hint ? el("span", { class: "hint", text: hint }) : null]);
    }

    private toggle(text: string, value: boolean, onChange: (value: boolean) => void, hint?: string): HTMLElement {
        const input = el("input", { type: "checkbox" });
        input.checked = value;
        input.addEventListener("change", () => onChange(input.checked));
        return el("label", { class: "field" }, [this.label(text, hint), input]);
    }

    private select(text: string, options: [string, string][], value: string, onChange: (value: string) => void): HTMLElement {
        const select = el(
            "select",
            {},
            options.map(([optionValue, label]) => el("option", { value: optionValue, text: label })),
        );
        select.value = value;
        select.addEventListener("change", () => onChange(select.value));
        return el("label", { class: "field" }, [this.label(text), select]);
    }

    private number(
        text: string,
        value: number | null,
        unit: string,
        onChange: (value: number | null) => void,
        options: { min: number; max: number; placeholder?: string },
    ): HTMLElement {
        const input = el("input", {
            type: "number",
            min: options.min,
            max: options.max,
            placeholder: options.placeholder ?? "",
            style: "width: 90px",
        });
        input.value = value === null ? "" : String(value);
        input.addEventListener("change", () => {
            if (input.value === "" && options.placeholder) {
                onChange(null);
                return;
            }
            const parsed = Math.round(Number(input.value));
            const clamped = Math.min(options.max, Math.max(options.min, Number.isFinite(parsed) ? parsed : options.min));
            input.value = String(clamped);
            onChange(clamped);
        });
        return el("label", { class: "field" }, [this.label(text), el("span", { class: "check" }, [input, unit])]);
    }

    private recordingFields(settings: Settings): Field[] {
        const quality = el("input", { type: "range", min: 18, max: 36, step: 1, id: "quality" });
        quality.value = String(settings.encodingQuality);
        const qualityLabel = el("span", { class: "muted", text: qualityText(settings.encodingQuality) });
        quality.addEventListener("input", () => {
            qualityLabel.textContent = qualityText(Number(quality.value));
        });
        quality.addEventListener("change", () => this.update((s) => (s.encodingQuality = Number(quality.value))));

        const folder = el("input", { type: "text", id: "folder", readonly: true });
        folder.value = settings.recordingsFolder;
        const browse = el("button", { type: "button", class: "btn", text: "参照" });
        browse.addEventListener("click", async () => {
            const picked = await open({ directory: true, defaultPath: settings.recordingsFolder });
            if (typeof picked === "string" && picked.length > 0) {
                folder.value = picked;
                this.update((s) => (s.recordingsFolder = picked));
            }
        });

        return [
            el("p", {
                class: "muted small",
                text: "ゲームのウィンドウを Windows 標準の画面キャプチャで録画します。LoL はボーダーレスかウィンドウモードで遊んでください。",
            }),
            this.select("解像度", RESOLUTIONS, settings.outputResolution ?? "", (value) =>
                this.update((s) => (s.outputResolution = value === "" ? null : (value as StdResolution))),
            ),
            this.select(
                "フレームレート",
                [
                    ["60", "60 fps"],
                    ["30", "30 fps"],
                ],
                String(Math.round(settings.framerate[0] / settings.framerate[1])),
                (value) => this.update((s) => (s.framerate = [Number(value), 1])),
            ),
            el("div", { class: "stack" }, [
                el("label", { for: "quality", class: "row-between" }, ["画質", qualityLabel]),
                quality,
                el("div", { class: "row-between muted small" }, [
                    el("span", { text: "きれい・ファイル大" }),
                    el("span", { text: "ファイル小" }),
                ]),
            ]),
            el("div", { class: "stack" }, [
                el("label", { for: "folder", text: "保存先" }),
                el("div", { class: "path-row" }, [folder, browse]),
            ]),
            this.toggle("ランク戦だけ録画する", settings.onlyRecordRanked, (value) =>
                this.update((s) => (s.onlyRecordRanked = value)),
            ),
        ];
    }

    private audioFields(settings: Settings): Field[] {
        const apps = settings.recordApplications.map((app) => app.toLowerCase());
        const browser = BROWSERS.find(([exe]) => apps.includes(exe));
        const browserExe = browser?.[0] ?? "brave.exe";
        const discordOn = apps.includes(DISCORD);

        const setApps = (browserOn: boolean, exe: string, discord: boolean) =>
            this.update((s) => {
                const others = s.recordApplications.filter((app) => {
                    const lower = app.toLowerCase();
                    return lower !== DISCORD && !BROWSERS.some(([b]) => b === lower);
                });
                s.recordApplications = [...(browserOn ? [exe] : []), ...(discord ? ["Discord.exe"] : []), ...others];
            });

        const browserSelect = el(
            "select",
            { "aria-label": "ブラウザの選択" },
            BROWSERS.map(([exe, name]) => el("option", { value: exe, text: name })),
        );
        browserSelect.value = browserExe;
        const browserCheck = el("input", { type: "checkbox" });
        browserCheck.checked = browser !== undefined;
        browserSelect.addEventListener("change", () => setApps(browserCheck.checked, browserSelect.value, discordOn));
        browserCheck.addEventListener("change", () => setApps(browserCheck.checked, browserSelect.value, discordOn));

        return [
            el("p", {
                class: "muted small",
                text: "それぞれ別のトラックとして保存します。再生するときに1つずつミュートできます。",
            }),
            this.toggle("ゲーム", settings.recordGameAudio, (value) => this.update((s) => (s.recordGameAudio = value))),
            this.toggle("マイク", settings.recordMicrophone, (value) => this.update((s) => (s.recordMicrophone = value)), "Windowsで既定にしているマイク"),
            el("label", { class: "field" }, [
                this.label("ブラウザ"),
                el("span", { class: "check" }, [browserSelect, browserCheck]),
            ]),
            this.toggle("Discord", discordOn, (value) =>
                setApps(browserCheck.checked, browserSelect.value, value),
            ),
        ];
    }

    private hotkeyFields(settings: Settings): Field[] {
        return [
            this.hotkey(
                "録画状態を表示",
                "試合中に「● REC 12:34」を3秒表示",
                settings.statusHotkey,
                (value) => this.update((s) => (s.statusHotkey = value), true),
            ),
            this.hotkey(
                "今の場面に印を付ける",
                "あとでシークバーやハイライトに使えます",
                settings.hightlightHotkey,
                (value) => this.update((s) => (s.hightlightHotkey = value), true),
            ),
            el("p", { class: "muted small", text: "ボタンを押してからキーを押すと設定できます。Backspaceで解除、Escでやめます。" }),
        ];
    }

    private hotkey(text: string, hint: string, value: string | null, onChange: (value: string | null) => void): HTMLElement {
        const button = el("button", { type: "button", class: "btn hotkey", text: formatHotkey(value) });
        button.addEventListener("click", () => {
            button.classList.add("listening");
            button.textContent = "キーを押してください…";
            this.capturing = (event: KeyboardEvent) => {
                event.preventDefault();
                if (event.key === "Escape") {
                    this.capturing = null;
                    button.classList.remove("listening");
                    button.textContent = formatHotkey(value);
                    return;
                }
                if (event.key === "Backspace" || event.key === "Delete") {
                    this.capturing = null;
                    onChange(null);
                    return;
                }
                const chord = chordFromEvent(event);
                if (chord === null) return;
                this.capturing = null;
                onChange(chord);
            };
        });
        return el("div", { class: "field" }, [this.label(text, hint), button]);
    }

    private highlightFields(settings: Settings): Field[] {
        const check = (label: string, value: boolean, change: (s: Settings, value: boolean) => void) => {
            const input = el("input", { type: "checkbox" });
            input.checked = value;
            input.addEventListener("change", () => this.update((s) => change(s, input.checked)));
            return el("label", { class: "check" }, [input, label]);
        };
        return [
            this.toggle("試合が終わったら自動で作る", settings.autoHighlight, (value) =>
                this.update((s) => (s.autoHighlight = value)),
            ),
            this.number("場面の前", settings.highlightBeforeSecs, "秒", (value) => this.update((s) => (s.highlightBeforeSecs = value ?? 5)), { min: 0, max: 60 }),
            this.number("場面の後", settings.highlightAfterSecs, "秒", (value) => this.update((s) => (s.highlightAfterSecs = value ?? 3)), { min: 0, max: 60 }),
            el("div", { class: "stack" }, [
                el("span", { class: "muted small", text: "入れる場面" }),
                el("div", { class: "checks" }, [
                    check("キル", settings.highlightKills, (s, v) => (s.highlightKills = v)),
                    check("アシスト", settings.highlightAssists, (s, v) => (s.highlightAssists = v)),
                    check("デス", settings.highlightDeaths, (s, v) => (s.highlightDeaths = v)),
                    check("ドラゴン・バロンなど", settings.highlightObjectives, (s, v) => (s.highlightObjectives = v)),
                ]),
            ]),
        ];
    }

    private storageFields(settings: Settings): Field[] {
        return [
            this.number(
                "録画の合計の上限",
                settings.maxRecordingsSizeGb,
                "GB",
                (value) => this.update((s) => (s.maxRecordingsSizeGb = value)),
                { min: 1, max: 10_000, placeholder: "上限なし" },
            ),
            this.number(
                "古い録画を消すまでの日数",
                settings.maxRecordingAgeDays,
                "日",
                (value) => this.update((s) => (s.maxRecordingAgeDays = value)),
                { min: 1, max: 3650, placeholder: "消さない" },
            ),
            el("p", { class: "muted small", text: "空欄にすると制限しません。お気に入りに入れた録画は自動では消しません。" }),
            this.number(
                "ゴミ箱に残す日数",
                settings.trashDays,
                "日",
                (value) => this.update((s) => (s.trashDays = value ?? 30)),
                { min: 1, max: 365 },
            ),
            el("p", { class: "muted small", text: "削除した動画はゴミ箱に入り、この日数がたつと完全に削除されます。" }),
            this.toggle("PCの起動時に自動で起動", settings.autostart, (value) => this.update((s) => (s.autostart = value))),
            this.toggle(
                "管理者として起動",
                settings.runAsAdmin,
                (value) => this.update((s) => (s.runAsAdmin = value)),
                "試合中に Alt+X を効かせるのに必要です。変更は次の起動から反映されます",
            ),
            this.toggle("削除する前に確認する", settings.confirmDelete, (value) => this.update((s) => (s.confirmDelete = value))),
        ];
    }
}

const TFT_PHASES: Record<string, string> = {
    None: "何もしていない",
    Lobby: "ロビー",
    Matchmaking: "マッチング中",
    ReadyCheck: "マッチング成立",
    ChampSelect: "試合の準備中",
    GameStart: "試合開始",
    InProgress: "試合中",
    Reconnect: "再接続中",
    WaitingForStats: "結果を待っています",
    PreEndOfGame: "試合終了",
    EndOfGame: "試合終了画面",
};

export function tftLines(status: TftStatus): string[] {
    if (!status.running) return ["TFTが起動していません。TFTを起動してから、もう一度押してください。"];
    const lines = [
        `TFT：起動しています（ゲーム画面${status.window ? "あり" : "なし"}）`,
        `つなぎ方：${status.source ?? "見つかりません"}`,
        `TFTとの接続：${status.api}`,
        `今の状態：${status.phase ? (TFT_PHASES[status.phase] ?? status.phase) : "分かりません"}`,
        `録画：${status.recording ? "録画中" : "していません"}`,
    ];
    if (status.lastResult) lines.push(`最後の動き：${status.lastResult}`);
    if (status.notes.length > 0) lines.push("――調べた内容――", ...status.notes);
    return lines;
}

function qualityText(value: number): string {
    if (value <= 21) return "とてもきれい";
    if (value <= 25) return "きれい";
    if (value <= 29) return "標準";
    if (value <= 32) return "軽め";
    return "とても軽い";
}

function formatHotkey(value: string | null): string {
    if (!value) return "未設定";
    return value
        .split("+")
        .map((part) => {
            const lower = part.trim().toLowerCase();
            if (lower === "ctrl" || lower === "control") return "Ctrl";
            if (lower === "alt") return "Alt";
            if (lower === "shift") return "Shift";
            if (lower === "win") return "Win";
            return lower.toUpperCase();
        })
        .join(" + ");
}

function chordFromEvent(event: KeyboardEvent): string | null {
    let key: string | null = null;
    if (/^Key[A-Z]$/.test(event.code)) key = event.code.slice(3).toLowerCase();
    else if (/^Digit[0-9]$/.test(event.code)) key = event.code.slice(5);
    else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(event.code)) key = event.code.toLowerCase();
    if (key === null) return null;

    const parts: string[] = [];
    if (event.ctrlKey) parts.push("ctrl");
    if (event.altKey) parts.push("alt");
    if (event.shiftKey) parts.push("shift");
    if (event.metaKey) parts.push("win");
    if (parts.length === 0 && !/^f\d+$/.test(key)) return null;
    return [...parts, key].join("+");
}
