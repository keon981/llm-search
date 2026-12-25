# 多家搜尋工具擴充計畫

> 狀態：四個迭代已完成，尚未發版；第 8 節驗收第 5 項要等發版並重啟 Claude Code 後測
> 日期：2026-12-25
> 基底：llm-search 0.2.1，加上分支 `feat/exa/highlights-objective`（迭代 1 會用到它新增的 `objective`）

## 1. 原則

- 工具有提供的功能就接，沒提供的就不列。
- 用哪一家由使用者設定。帳號、方案、費用是使用者和那一家之間的事，llm-search 不檢查、不提醒。
- 一份清單就是依序嘗試：失敗換下一家，全部失敗就回錯誤，附上每一家的原因。清單只有一家時，失敗就直接回錯誤。

## 2. 四個迭代

| 迭代 | 內容 | 沒有新設定時 |
|---|---|---|
| 1（完成） | 支援 Keenable | 行為不變 |
| 2（完成） | `verify` 可設多家，預設 `brave`、`tavily` | 家數不變，修正來源被截掉的 bug |
| 3（完成） | `research` 可設一家或多家，預設 `tavily` | 行為不變 |
| 4（完成） | 單次呼叫臨時換家（`--quick exa`） | 行為不變 |

每個迭代完成並通過檢查後 commit 一次，都在 `feat/exa/highlights-objective` 分支上。

## 3. 各家功能對照

| 家 | 搜尋（`quick`／`deep`／`verify`） | 抓網頁 | `research` |
|---|---|---|---|
| Brave | 有 | — | Answers 研究模式 |
| Tavily | 有 | 有 | Research |
| Exa | 有 | 有 | Agent |
| TinyFish | 有 | 有 | TinyResearch |
| Firecrawl | 有 | 有 | Agent |
| Keenable | 有（迭代 1） | 有（迭代 1） | — |
| Grok | 獨立引擎，維持現狀 | — | multi-agent |

清單裡寫了沒有該功能的家（例如 `research` 寫 `keenable`），和寫錯名稱一樣處理：啟動時報錯並列出可用名稱。

## 4. 設定寫法

| 變數 | 設定檔欄位 | 預設 |
|---|---|---|
| `LLM_SEARCH_VERIFY_PROVIDERS` | `verify_providers` | `brave,tavily` |
| `LLM_SEARCH_RESEARCH_PROVIDERS` | `research_providers` | `tavily` |

- 只用清單裡的家。現有的 `*_ORDER` 不變，仍會把沒列到的家接在後面。
- 沒有 key 的家跳過，和現有行為相同。
- 一家寫字串，多家寫陣列：

  | 位置 | 一家 | 多家 |
  |---|---|---|
  | `~/.claude.json` 的 `env`（只能放字串） | `"exa"` | `"exa,tavily"` 或 `"[\"exa\",\"tavily\"]"` |
  | `config.toml` | `"exa"` | `["exa", "tavily"]` |

  `config.toml` 目前只收陣列，這兩個欄位要另外支援字串。

## 5. 迭代 1：Keenable

- 搜尋用 `POST /v1/search`，抓網頁用 `POST /v1/fetch`（一次最多 20 個網址）。
- 有 key 才啟用，預設排在每條鏈的最後。要當主力就寫進順序變數。
- 變數：`KEENABLE_API_KEY`、`KEENABLE_API_URL`、`KEENABLE_ENABLED`；HTTP 模式的標頭是 `X-Keenable-Api-Key`。

Keenable 收到不認識的欄位會回 400，所以只送這些：

| llm-search | Keenable |
|---|---|
| `query`、`max_results`、`exclude_domains` | 同名欄位 |
| `objective` | `objective`；上限 1,000 字元（工具是 4,096），超過就截短並寫進 `warnings` |
| `include_domains` | 一個用 `site`；多個改寫成 query 內的 `site:a OR site:b` |
| 日期條件 | `published_after`、`published_before` |
| — | `snippet_max_length` 固定 2,000，避免回應過長 |
| — | `disable_cards` 固定 `true`，只留網頁來源 |

**要改**：新增 `src/providers/keenable.rs`；`src/service.rs`、`src/config.rs`、`src/http.rs`、`src/main.rs`、`.env.example`。`src/http.rs` 的 `SECRET_ENV_KEYS` 也要加，否則遠端模式會讓別人用到伺服器的 key。

**驗收**

1. 送出的請求只含上表欄位；`objective` 1,000 字元原樣送出，1,001 字元截短。
2. 一個和多個 `include_domains` 都只回指定網域。
3. 失敗時換下一家，並列在 `fallbacks`。
4. 沒填 key 時，所有工具的行為和 0.2.1 相同。
5. HTTP 模式下，伺服器環境的 key 不會進入請求設定。

## 6. 迭代 2：`verify` 多家

**先修 bug**：`verify` 目前先放 Brave 的結果、再接 Tavily，最後截到 `max_results`，所以 Tavily 的來源會被整批截掉。2026-12-25 用 0.2.1 實測，要 5 筆，回來 5 筆全是 Brave。

```
verify → 清單內的家同時搜
       → 輪流取：每家第 1 名、每家第 2 名……，網址去重
       → 截到 max_results
       → 全部失敗才用其餘已設定的家（現有行為）
```

**要改**：`src/service.rs`（合併方式，以及寫死的 `brave`、`tavily`）、`src/config.rs`、`src/mcp.rs` 的說明。

**驗收**

1. 兩家各回 5 筆不同網址、`max_results=5` 時，兩家都在結果裡。先寫這個測試，確認它在現有程式碼上失敗。
2. 沒設變數時只呼叫 Brave 和 Tavily，各一次。
3. 設三家時各呼叫一次；其中一家失敗，其餘照常回傳。

## 7. 迭代 3：`research` 多家

```
research → 依清單順序執行
         ├ 完成   → 回報告
         ├ 失敗   → 換下一家
         └ 還在跑 → 回 research_id，之後用它續查
```

「還在跑」不算失敗，和現在的 Tavily 行為相同。

| 家 | 呼叫方式 | `mini`／`auto`／`pro` | 續查 |
|---|---|---|---|
| Tavily | 現有 | `mini`／`auto`／`pro` | 可以，編號維持原樣 |
| Exa | `POST /agent/runs`，再查狀態 | effort `low`／`medium`／`high` | 可以，`exa:…` |
| TinyFish | `POST /v1/automation/run-research-async`，再查狀態；主機是 `agent.tinyfish.ai` | `deep`／`deep`／`max` | 可以，`tinyfish:…` |
| Firecrawl | `POST /v2/agent`，再查狀態 | effort `low`／`medium`／`high` | 可以，`firecrawl:…` |
| Brave | `POST /res/v1/chat/completions`，`enable_research`，只能串流 | 研究 120／180／300 秒 | 沒有編號，等到完成 |
| Grok | `POST /v1/responses`，模型 `grok-4.20-multi-agent`；沿用現有連線與解析 | effort `low`／`medium`／`high` | 不做，等到完成 |

- 現有流程寫死 Tavily 的格式，改成每家自己負責「開始」和「查狀態」，共用流程只管等待、換家、續查。
- Firecrawl 回的是結構化資料。使用者沒給 `output_schema` 時，送一份「報告加來源清單」的結構，轉成和其他家相同的輸出。
- Brave 的研究模式不回引用，所以 `sources` 是空的。
- 那一家沒有的參數就不送，並列在 `warnings`（現有做法）。
- 等待上限不變（`mini` 300 秒，其他 900 秒，可用現有變數調整）。

**要改**：`src/service.rs`、`src/providers/` 各家、`src/config.rs`（含 `TINYFISH_RESEARCH_API_URL`）、`src/mcp.rs` 的說明。

**驗收**

1. 沒設變數時，送給 Tavily 的請求和輸出與 0.2.1 相同。
2. 每一家都能完成一次研究，輸出格式一致。
3. 第一家失敗時換第二家；全部失敗時列出每家原因。
4. 還在跑時不會換家；四種編號都能續查到正確的家。
5. 字串和陣列、環境變數和設定檔，結果都相同。

## 8. 迭代 4：臨時換家

`web_search` 新增參數 `providers`，收字串或陣列。這次呼叫就用這份清單，取代設定裡的。

| 使用者輸入 | 模型送出 |
|---|---|
| `--quick exa` | `mode=quick, providers="exa"` |
| `--deep keenable,tavily` | `mode=deep, providers=["keenable","tavily"]` |
| `--verify exa,brave` | `mode=verify, providers=["exa","brave"]` |
| `--research tinyfish` | `mode=research, providers="tinyfish"` |

- 清單裡的家都失敗就回錯誤，不退回預設順序。
- `--quick exa` 由模型轉成參數，因為 MCP 伺服器看不到使用者的訊息。這個約定寫在參數說明裡。
- 伺服器不記狀態。「本輪」是模型在這一輪每次搜尋都帶上參數，結果的 `search_provider` 會標明實際用了哪一家。
- 使用者沒要求時，模型不帶這個參數。
- `grok` 只能用在 `--research`，因為它在其他模式是獨立引擎。

**要改**：`src/tool_params.rs`、`src/model/tool.rs`、`src/service.rs`、`src/mcp.rs`。

**驗收**

1. 四種模式都只呼叫清單裡的家。
2. 都失敗時回錯誤，不呼叫預設的家。
3. 名稱錯誤、沒有該功能、沒有 key，都有清楚的錯誤訊息。
4. 下一次不帶參數就回到預設。
5. 在 Claude Code 實際輸入 `--quick exa …`，`search_provider` 是 `exa`。

## 9. 共同事項

- 自動測試用假伺服器，不需要任何 key。
- 每個迭代都跑 `cargo fmt --check`、clippy 和測試，stdio 與 `--features http` 都要過。
- 每個迭代同步更新 `provider_status`、`doctor`、`README.md`、`README.zh.md`、`docs/CONFIGURATION.md`、`docs/ARCHITECTURE.md`。
- `SERVER_INSTRUCTIONS` 已用滿 2,048 字元，新說明寫在參數描述，寫死的家名改成通用說法。

## 附錄：官方文件

- Keenable：<https://docs.keenable.ai>
- Exa Agent：<https://exa.ai/docs/reference/agent-api-guide>
- TinyFish：<https://docs.tinyfish.ai/research-api/reference.md>
- Tavily：<https://docs.tavily.com/documentation/api-reference/endpoint/research>
- Firecrawl：<https://docs.firecrawl.dev/features/agent.md>
- Brave：<https://api-dashboard.search.brave.com/documentation/services/answers>
- Grok：<https://docs.x.ai/developers/model-capabilities/text/multi-agent>
