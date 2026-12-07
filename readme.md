# LoL Recorder

League of Legends専用の、軽い自動録画アプリです。
試合が始まると自動で録画を始め、試合が終わると止めます。キル・アシストの場面に印を付け、ハイライトも自動で作ります。

[LeagueRecord](https://github.com/FFFFFFFXXXXXXX/league_record)（FX作、GPLv3）をもとに、画面・音声・ハイライトまわりを作り直したものです。

## できること

| 機能 | 内容 |
|---|---|
| 自動録画 | 試合の開始で録画を始め、終了で止める。手で操作する必要はない |
| イベントの印 | キル・アシスト・デス・ドラゴンやバロン・建物の破壊をシークバーに印として表示。押すとその場面の2秒前に飛ぶ |
| ハイライト | 試合後に、キルとアシストの前後を切り出して1本の動画にまとめる（入れる場面と前後の秒数は設定で変えられる） |
| 音声の分離 | ゲーム・マイク・ブラウザ・Discordを別々の音声トラックで保存。再生するときに1つずつミュートできる |
| ライブラリ | 試合をチャンピオンのアイコン・勝敗・KDA付きで一覧表示。勝敗・ランク・ハイライトの有無・お気に入りで絞り込み |
| 録画状態の確認 | 試合中に Alt+X を押すと、右上に「● REC 12:34」を3秒表示する（キーは設定で変更できる） |
| 設定画面 | 画質・解像度・fps・保存先・音声・ショートカット・ハイライト・容量の上限を、アプリの画面から変えられる |

## 軽くするための工夫

- **映像の圧縮はグラボの専用回路（NVENC など）で行う**ため、ゲームのCPU負担がほとんど増えない
- **試合中は画面を出さない**。アプリはタスクトレイにいるだけで、ライブラリは開いたときだけ動く
- **ゲームの上に何も重ねない**。Alt+X の表示も、押したときに3秒だけ出す
- **重い処理は試合が終わってから**行う。ハイライト作成と音声の切り出しは、圧縮し直さずにコピーするだけなので数秒で終わる
- 本体は Rust で書かれていて、待機中はほとんどメモリを使わない

## 録画の方式について

既定では、**Windows標準の画面キャプチャを使ってゲームのウィンドウを撮る方式**で録画します。

ゲームの中に入り込んで撮る方式は、LoLではアンチチート（Vanguard）の影響で映像が真っ黒になることがあります。OBSやMedalも、真っ黒になったときはこの方式を案内しています。そのため **LoLはボーダーレスかウィンドウモードで遊んでください**（フルスクリーンでは撮れません）。

設定画面の「画面の取り込み方式」で「ゲームキャプチャ」に戻すこともできます。録画が真っ黒だった場合は、再生画面にその旨が表示されます。

## インストール

1. このリポジトリの「Actions」タブを開き、成功しているビルドを選ぶ
2. 「Artifacts」の **LoL-Recorder-installer** をダウンロードして展開する
3. `LoL Recorder_…_x64-setup.exe` を実行する

自分で起動すると画面が開きます。PCの起動時に自動で起動するように設定した場合は、タスクトレイに入った状態で起動します。

## 保存されるファイル

録画フォルダ（既定は `ビデオ\league_recordings`）に、次のように保存されます。

```
league_recordings/
├─ 2026-12-07_17-59.mp4        録画（音声トラック1はすべての音をまとめたもの）
├─ 2026-12-07_17-59.json       試合データ（チャンピオン・KDA・イベント・音声トラック名）
├─ highlights/
│   └─ 2026-12-07_17-59.mp4    ハイライト
└─ .tracks/
    └─ 2026-12-07_17-59/       再生時に使う、音声トラックごとのファイル
```

録画を削除したり名前を変えたりすると、ハイライトと音声トラックのファイルも一緒に削除・変更されます。

## しくみ

```
LoLの公式API（PC内）──試合の開始・終了、試合後のイベント──▶ 本体（Rust）
                                                            │
                         録画エンジン（OBSのlibobsを別プロセスで実行）◀─┘
                                    │ 映像（NVENC）＋音声5トラック
                                    ▼
                                 mp4 ファイル ──試合後──▶ ffmpeg（ハイライト・音声の切り出し）
                                    │
                                    ▼
                         ライブラリ画面（Tauri / TypeScript）
```

- 試合の検知とイベントの取得には、LoLのクライアントがPC内で公開している公式のAPIだけを使います
- 録画エンジンは [libobs-recorder](https://github.com/kanmomosan9-web/libobs-recorder)（このプロジェクト用に音声トラックの分離と画面キャプチャ方式の切り替えを追加）を使います

## 開発

ビルドはGitHub Actionsで行います。push すると自動でインストーラーが作られます（`.github/workflows/build.yml`）。

手元でビルドする場合は、Rust（nightly）、Bun、Visual Studio Build Tools が必要です。

```powershell
bun install --linker=isolated
bun run --bun tauri build
```

ハイライト作成用の `ffmpeg.exe` を `src-tauri/target/ffmpeg/ffmpeg.exe` に置いてからビルドしてください。

### テスト

```powershell
bun test
```

画面側の処理（イベントの判定、マルチキルの判定、印の切り替えなど）のテストです。GitHub Actionsでもビルドの前に毎回実行します。
ハイライトの区間をまとめる処理のテストは `src-tauri/src/postprocess.rs` にあります（`cargo test`）。

## ライセンス

GNU General Public License v3（またはそれ以降）です。もとの LeagueRecord と同じライセンスです。

- [LeagueRecord](https://github.com/FFFFFFFXXXXXXX/league_record) — GPLv3 or later
- [obs-studio / libobs](https://github.com/obsproject/obs-studio) — GPLv2
- [FFmpeg](https://ffmpeg.org/)（LGPL版のビルドを同梱）— LGPL
- チャンピオンのアイコンは [Community Dragon](https://www.communitydragon.org/) から表示時に読み込みます

このアプリはRiot Gamesが承認・支援しているものではありません。League of Legends は Riot Games, Inc. の商標です。
