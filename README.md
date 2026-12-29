# MindMap

用 Rust + [GPUI](https://www.gpui.rs/) 寫的 Windows 心智圖編輯器。整張圖可以只用鍵盤編輯，每個節點都能附一份 Markdown 文件，也能匯出成 PNG、CSV、樹狀圖或可互動的網頁。

![主畫面](docs/images/overview.png)

## 下載

到 [Releases](https://github.com/S1521121119/MindMap/releases) 下載 `mind_map.exe`，不用安裝就能直接執行。執行檔已經靜態連結 C 執行階段，乾淨的 Windows 10/11 也不必另外安裝 VC++ 可轉散發套件。

## 功能

- **心智圖畫布**：自動排版，名稱太長時自動換行。支援縮放（20%～500%）、平移、展開與收合，右下角有小地圖。
- **鍵盤優先**：`Tab` 新增子節點，`Enter` 新增兄弟節點，方向鍵移動選取，`F2` 改名，輸入數字可以直接跳到對應編號的兄弟節點。
- **多選**：可以用 `Ctrl` + 點擊、`Shift` + 方向鍵或框選一次選取多個節點，再一起剪下、複製、刪除或群組（`Ctrl+G`）。
- **拖曳搬移與複製**：拖動節點時會預覽落點，可以放到目標節點之前、之後或底下；拖曳時按住 `Ctrl` 改成複製。
- **復原／重做**：所有樹的編輯都能復原。
- **待辦節點（TaskNode）**：`Ctrl+Shift+T` 把節點變成待辦，名稱左邊多一個勾選框；`Ctrl+T` 或點勾選框在 To Do → On Going → Done 之間循環。父節點也是待辦時，狀態由待辦子節點自動推算（全部完成才算完成），開「顯示子節點數」時顯示 `(完成數/待辦數)`。「檢視 > 待辦」可以只顯示某些狀態。以舊版程式開啟並存檔會丟掉待辦狀態。
- **節點文件**：按 `Ctrl+Enter` 直接在程式裡編寫這個節點的 Markdown 文件，按「存檔」才會寫出檔案；有文件的節點按 `Space` 或點文件圖示是預覽。編輯與預覽用 `Ctrl+P` 切換，也可以按「外部開啟」交給系統預設的編輯器。文件存放在 `.mindmap` 檔旁邊的 `{檔名}_docs/` 資料夾。
- **檔案格式**：以 `.mindmap` 原生格式存檔，也能開啟與匯入 CSV（支援用 `|` 展開多個項目），還可以把檔案直接拖進視窗開啟。「檔案 > 最近開啟的檔案」列出最近 10 個檔案，記錄在執行檔旁邊的 `recent.txt`。
- **匯出**：可以匯出 PNG 圖片（能直接複製到剪貼簿）、CSV、樹狀圖（`├─`、`└─`，待辦節點前加 `[ ] `、`[-] `、`[v] `），以及網頁（.html）。匯出不套用「檢視 > 待辦」的篩選；CSV 不保存待辦狀態。「工具 > 匯出」匯出整份檔案；右鍵選單的「匯出選取項目」只匯出選取的節點，範圍從它們最近的共同祖先開始，只保留通往選取節點的路徑和選取節點的整個子樹。

### 多選與顯示編號

![多選](docs/images/multi-select.png)

### 右鍵選單

![右鍵選單](docs/images/context-menu.png)

### 匯出樹狀圖

![匯出樹狀圖](docs/images/export-text.png)

### 匯出網頁

「工具 > 匯出 > 網頁 (.html)」會產生單一個 .html 檔，用瀏覽器打開就能看，不需要網路：

- 心智圖是唯讀的，可以點擊或用快捷鍵展開、收合（方向鍵、`Space`、`*`、數字鍵盤 `/`）。
- 有文件的節點按 `Enter` 或點文件圖示，Markdown 文件會顯示在右側面板；面板寬度可以拖曳調整，`Esc` 關閉。
- 文件裡的 mermaid 圖在匯出時就轉成 SVG，引用的本機圖片也會內嵌進檔案，網頁裡沒有任何 JavaScript 函式庫。

![匯出網頁](docs/images/export-html.png)

## CSV 格式

每一列是一條從第一層到葉節點的路徑。第一列如果是 `Level1,...` 表頭就會略過。一格裡用 `|` 隔開多個名稱時，會展開成多條路徑：

```csv
Level1,Level2,Level3
產品規劃,目標,提升留存率|擴大海外市場
產品規劃,團隊,設計|前端|後端|測試
```

## 常用快捷鍵

| 按鍵 | 動作 |
| :--- | :--- |
| `Tab` / `Enter` / `Shift+Enter` | 插入子項／插入在後面／插入在前面 |
| `F2` | 改名 |
| `Delete` | 刪除 |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | 複製／剪下／貼在後面 |
| `Ctrl+Shift+V` | 貼在前面 |
| `Ctrl+Alt+V` / `Ctrl+Alt+Shift+V` | 貼成最後一個／第一個子節點 |
| `Ctrl+Shift+C` | 複製節點路徑 |
| `Ctrl+Z` / `Ctrl+Y` | 復原／重做 |
| `Ctrl+G` | 群組 |
| `Ctrl+Shift+T` | 切換節點樣式（一般節點 ↔ 待辦節點） |
| `Ctrl+T` | 切換待辦狀態（To Do → On Going → Done） |
| `Ctrl+A` | 全選 |
| `Ctrl+Space` / `Ctrl` + 點擊 | 切換多選 |
| `Ctrl` + 方向鍵 | 保留多選，只移動選取：`↑` `↓` 在同層節點間移動（可跨父節點），`←` 到父節點，`→` 到子節點 |
| `Shift+↑` / `Shift+↓` | 範圍多選同層節點（可跨父節點） |
| `Shift+Home` / `Shift+End` | 範圍多選到第一個／最後一個兄弟節點 |
| `Space` | 有文件的節點：預覽文件（再按一次或 `Esc` 關閉，`↑` `↓` 捲動，`Ctrl+Enter` 改成編輯）；沒有文件的節點：切換展開 |
| `*` / 數字鍵盤 `/` | 展開或收合整個子樹 |
| `Shift+→` | 收合中就展開，已展開等同 `→` |
| `Shift+←` | 展開中就收合，否則等同 `←` |
| `Alt+↑` / `Alt+↓` | 和兄弟節點交換位置 |
| `Alt+Home` / `Alt+End` | 移到兄弟節點的最上面／最下面 |
| `Ctrl+Enter` | 編輯節點文件（`Ctrl+S` 存檔，`Ctrl+P` 切換預覽，`Esc` 關閉） |
| `Ctrl+Delete` | 刪除節點文件（移到資源回收筒） |
| `Ctrl` + 滾輪、`Ctrl++` / `Ctrl+-` | 縮放 |
| `Ctrl+0` / `Ctrl+Alt+0` | 重設縮放／符合視窗 |
| `Shift+Alt+I` / `Shift+Alt+N` | 顯示編號／顯示子節點數 |
| 右鍵拖曳、`Shift` + 左鍵拖曳 | 平移畫布 |

完整的行為規格請見 [docs/mindmap-gpui-migration.md](docs/mindmap-gpui-migration.md)。

## 從原始碼建置

需要 Rust（edition 2024）和 MSVC 工具鏈：

```powershell
cargo build --release
```

建置好的執行檔在 `target/release/mind_map.exe`。也可以在命令列帶入檔案路徑，啟動時直接開啟那個檔案：

```powershell
mind_map.exe plan.mindmap
```
