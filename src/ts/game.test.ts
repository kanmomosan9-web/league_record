import { describe, expect, test } from "bun:test";

import type { GameEvent, GameMetadata, MarkerFlags } from "./bindings";
import { formatTime } from "./dom";
import { detailLabel, kindEnabled, outcomeLabel, queueName, result, scoreLabel, timeline, toggleKind, videoFolder, videoName } from "./game";

const ME = 3;

function kill(timestamp: number, killer: number, victim: number, assists: number[] = []): GameEvent {
    return {
        ChampionKill: {
            killer_id: killer,
            victim_id: victim,
            assisting_participant_ids: assists,
            position: { x: 0, y: 0 },
        },
        timestamp,
    };
}

function metadata(events: GameEvent[], overrides: Partial<GameMetadata> = {}): GameMetadata {
    return {
        favorite: false,
        matchId: { gameId: 1, platformId: "JP1" },
        ingameTimeRecStartOffset: 10,
        highlights: [],
        audioTracks: [],
        queue: { id: 420, name: "ランク（ソロ/デュオ）", isRanked: true },
        player: { gameName: "a", tagLine: "b" },
        championName: "アーリ",
        championId: 103,
        participantId: ME,
        stats: {
            kills: 0,
            deaths: 0,
            assists: 0,
            largestMultiKill: 0,
            totalMinionsKilled: 0,
            neutralMinionsKilled: 0,
            visionScore: 0,
            gameEndedInEarlySurrender: false,
            gameEndedInSurrender: false,
            win: true,
        },
        events,
        ...overrides,
    };
}

const ALL_ON: MarkerFlags = {
    kill: true,
    death: true,
    assist: true,
    structure: true,
    dragon: true,
    herald: true,
    atakhan: true,
    baron: true,
};

describe("timeline", () => {
    test("classifies kills, assists and deaths of the player only", () => {
        const events = timeline(
            metadata([kill(100_000, ME, 7), kill(200_000, 1, 8, [ME]), kill(300_000, 6, ME), kill(400_000, 1, 9)]),
        );
        expect(events.map((event) => event.kind)).toEqual(["kill", "assist", "death"]);
    });

    test("converts game time to video time using the recording offset", () => {
        const [first] = timeline(metadata([kill(100_000, ME, 7)]));
        expect(first?.time).toBe(90);
    });

    test("drops events that happened before the recording started", () => {
        expect(timeline(metadata([kill(5_000, ME, 7)]))).toEqual([]);
    });

    test("labels kills within 10 seconds as multi kills", () => {
        const labels = timeline(
            metadata([kill(100_000, ME, 6), kill(105_000, ME, 7), kill(112_000, ME, 8), kill(200_000, ME, 9)]),
        ).map((event) => event.label);
        expect(labels).toEqual(["キル", "ダブルキル", "トリプルキル", "キル"]);
    });

    test("names dragons and includes manual marks", () => {
        const dragon: GameEvent = {
            EliteMonsterKill: {
                killer_id: 1,
                monster_type: { monsterType: "DRAGON", monsterSubType: "FIRE_DRAGON" },
                assisting_participant_ids: [],
            },
            timestamp: 300_000,
        };
        const events = timeline(metadata([dragon], { highlights: [400_000] }));
        expect(events.map((event) => [event.kind, event.label])).toEqual([
            ["objective", "インファーナルドラゴン"],
            ["mark", "自分で付けた印"],
        ]);
    });

    test("sorts events by time", () => {
        const times = timeline(metadata([kill(300_000, ME, 7), kill(100_000, ME, 8)])).map((event) => event.time);
        expect(times).toEqual([90, 290]);
    });
});

describe("marker flags", () => {
    test("objective toggles all monster flags together", () => {
        const off = toggleKind("objective", ALL_ON);
        expect(off.dragon || off.herald || off.baron || off.atakhan).toBe(false);
        expect(kindEnabled("objective", off)).toBe(false);
        expect(kindEnabled("objective", toggleKind("objective", off))).toBe(true);
    });

    test("manual marks are always shown", () => {
        expect(kindEnabled("mark", { ...ALL_ON, kill: false })).toBe(true);
    });
});

describe("helpers", () => {
    test("result treats early surrender as remake", () => {
        const base = metadata([]);
        expect(result(base)).toBe("win");
        expect(result({ ...base, stats: { ...base.stats, win: false } })).toBe("loss");
        expect(result({ ...base, stats: { ...base.stats, gameEndedInEarlySurrender: true } })).toBe("remake");
        expect(result(null)).toBeNull();
    });

    test("tft games show placement instead of kills", () => {
        const base = metadata([]);
        const tft = { ...base, championName: "TFT", championId: null, tft: { placement: 3, level: 8, players: 8 } };
        expect(result(tft)).toBe("win");
        expect(outcomeLabel(tft)).toBe("3位");
        expect(scoreLabel(tft)).toBe("3位");
        expect(detailLabel(tft)).toBe("3位（8人中） · レベル 8");
        const sixth = { ...tft, stats: { ...tft.stats, win: false }, tft: { placement: 6, level: 7, players: 8 } };
        expect(result(sixth)).toBe("loss");
        const unknown = { ...tft, tft: { placement: null, level: null, players: null } };
        expect(result(unknown)).toBeNull();
        expect(scoreLabel(unknown)).toBe("TFT");
        expect(detailLabel(unknown)).toBe("順位データなし");
        expect(outcomeLabel(base)).toBe("勝利");
    });

    test("queue names for practice tool and custom games", () => {
        expect(queueName(metadata([], { queue: { id: -1, name: "x", isRanked: false } }))).toBe("練習ツール");
        expect(queueName(metadata([], { queue: { id: 0, name: "x", isRanked: false } }))).toBe("カスタム");
    });

    test("video name drops the extension", () => {
        expect(videoName("2026-12-07_17-59.mp4")).toBe("2026-12-07_17-59");
        expect(videoName("noext")).toBe("noext");
        expect(videoName("highlights/2026-12-07_17-59.mp4")).toBe("2026-12-07_17-59");
        expect(videoName("clips/a_1m00s-1m20s.mp4")).toBe("a_1m00s-1m20s");
        expect(videoFolder("clips/a.mp4")).toBe("clips/");
        expect(videoFolder("a.mp4")).toBe("");
    });

    test("formatTime", () => {
        expect(formatTime(0)).toBe("0:00");
        expect(formatTime(65.9)).toBe("1:05");
        expect(formatTime(3725)).toBe("1:02:05");
        expect(formatTime(Number.NaN)).toBe("0:00");
    });
});
