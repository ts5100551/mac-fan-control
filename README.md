<p align="center">
  <img src="assets/icon.svg" width="140" alt="Fanlet 圖示">
</p>

# Fanlet

用 Rust 寫的 macOS 選單列風扇控制程式，可以固定轉速，也可以依溫度自動調速。結束程式、當機或睡眠時，風扇都會交還給系統控制。

> [!IMPORTANT]
> **只支援 `MacBookPro18,3`（14 吋 MacBook Pro，M1 Pro，2021）。** 其他機型無法安裝背景服務，因此不會寫入風扇設定。

![設定面板：上方是溫度與轉速，下方是可拖曳的調速曲線](assets/screenshot.png)

<p align="center"><sub>設定面板，圖中的數值為示範資料</sub></p>

## 功能

- **固定轉速**：以 0–100% 設定，0% 是風扇的最低轉速，100% 是最高轉速。
- **依溫度調速**：用 2 到 10 個控制點畫出曲線，兩個點就是線性調速。
- **多組設定檔**：直接從選單列切換，隨時可以回到系統自動。
- **可選溫度來源**：CPU 平均、GPU 平均、CPU/GPU 最熱值，或任一感測器。
- **選單列圖示**：轉速越高，橘色葉片越多，游標停留會顯示溫度與轉速。
- **即時走勢**：面板顯示最近 5 分鐘的溫度與轉速變化，並在曲線上標出目前位置。
- **過熱保護**：溫度過高時強制全速，無法關閉。

左右兩顆風扇共用同一個百分比設定，不能分開調整。介面只有繁體中文。

## 系統需求

- `MacBookPro18,3`，可以用 `sysctl -n hw.model` 確認
- macOS：只在 macOS 26 上測試過
- [Rust](https://rustup.rs) 1.95 以上，以及 Xcode Command Line Tools（`xcode-select --install`）
- 管理者權限，用來安裝背景服務

## 安裝

目前沒有提供編譯好的版本，需要自行建置。

1. 下載並建置：

   ```bash
   git clone https://github.com/ts5100551/mac-fan-control.git
   cd mac-fan-control
   ./scripts/bundle.sh
   ```

2. 安裝背景服務。macOS 只允許 root 寫入風扇設定，所以需要 `sudo`：

   ```bash
   sudo ./target/release/fanlet install
   ```

3. 安裝並開啟 App：

   ```bash
   cp -R "dist/Fanlet.app" /Applications/
   open "/Applications/Fanlet.app"
   ```

選單列出現風扇圖示就完成了。第一次開啟時是「自動」，選擇設定檔之後才會開始控制風扇。

> [!WARNING]
> 請不要同時使用其他風扇控制程式。偵測到 Macs Fan Control 正在執行，或風扇設定被其他程式改寫時，本程式會停止控制並顯示原因。

## 使用方式

### 選單列

| 項目 | 作用 |
|---|---|
| 自動 | 交還系統控制 |
| 各設定檔 | 切換並立即套用 |
| 開啟視窗… | 查看溫度與轉速、編輯設定檔 |
| 登入時啟動 | 登入後自動執行，下次登入時生效 |
| 結束並恢復自動 | 結束程式，風扇交還系統 |

圖示以橘色葉片的數量表示轉速，左右轉速不同時以較快的一顆為準：

- **停轉**：整顆白色，在淺色選單列上則是黑色。
- **轉動中**：轉速越高，橘色葉片越多。
- **全速**：整顆橘色。

中心實心代表本程式正在控制風扇，空心代表由系統控制。

### 預設的設定檔

| 名稱 | 行為 |
|---|---|
| 安靜 | 65°C 起開始調速，95°C 時到 60% |
| 開發 | 50°C 起開始調速，65°C 為 30%，80°C 為 65%，90°C 為 100% |
| 全速 | 固定 100% |

「安靜」和「開發」都依 CPU 平均溫度調速。溫度低於曲線的第一個點時，風扇會交還系統控制，因此仍然可以完全停轉。

### 編輯設定檔

在視窗裡拖曳曲線上的方塊，或直接輸入溫度與百分比。橘點是目前溫度在這條曲線上對應的轉速，方便在套用前預覽。降溫時有 3°C 的緩衝，實際轉速可能略高。

按「套用並使用」會儲存並立即啟用；按「只儲存」不會切換設定檔，但如果修改的是使用中的設定檔，也會立即生效。

設定存放在 `~/Library/Application Support/fanlet/config.json`。檔案如果損壞，程式會顯示錯誤，不會用預設值覆蓋它。

### 指令列

執行檔位於 `target/release/fanlet`，也包含在 App 的 `Contents/MacOS/` 裡。

| 指令 | 作用 |
|---|---|
| `fanlet` | 啟動選單列程式 |
| `fanlet window` | 開啟設定視窗 |
| `fanlet status` | 顯示溫度、轉速與背景服務狀態 |
| `fanlet set <0-100>` | 以固定百分比控制，按 Ctrl-C 恢復自動 |
| `sudo fanlet install` | 安裝或更新背景服務 |
| `sudo fanlet uninstall` | 移除背景服務並恢復自動 |

同一時間只能有一個程式控制風扇。使用 `set` 之前，請先把選單列切到「自動」。

## 安全設計

- **控制權綁在連線上**：App 結束、當機，或超過 10 秒沒有回應，背景服務就會恢復自動。
- **背景服務會自行復原**：意外結束時由 launchd 重新啟動，啟動後先恢復自動。
- **睡眠前恢復自動**：喚醒後再重新套用設定檔。
- **過熱保護**：使用設定檔時，CPU/GPU 最熱值連續 5 秒達到 100°C 就強制全速，降到 90°C 才解除。
- **避免忽快忽慢**：升溫會立即反應，降溫超過 3°C 才會降速。
- **讀不到溫度就不控制**：恢復自動並顯示原因，不會沿用舊的數值。
- **權限最小化**：只有背景服務以 root 執行，而且只接受安裝者（與 root）的連線。它只接受轉速設定，不提供任意寫入 SMC 的功能。

> [!CAUTION]
> 控制風扇會影響散熱，請自行承擔使用風險。過熱保護的邏輯通過了單元測試，但沒有在真實的 100°C 高溫下觸發過。

## 更新

先從選單列結束 App，再於專案資料夾執行：

```bash
git pull
./scripts/bundle.sh
sudo ./target/release/fanlet install
rm -rf "/Applications/Fanlet.app"
cp -R "dist/Fanlet.app" /Applications/
open "/Applications/Fanlet.app"
```

### 從 Mac Fan Control 換到 Fanlet

本程式原名 Mac Fan Control。裝過舊版的話，不用先解除安裝，照以下步驟更換：

1. 從舊版的選單列選「結束並恢復自動」。
2. 在專案資料夾建置，並安裝新的背景服務。安裝時會先停止並移除舊的背景服務，兩者不會同時控制風扇：

   ```bash
   git pull
   ./scripts/bundle.sh
   sudo ./target/release/fanlet install
   ```

3. 換掉 App：

   ```bash
   rm -rf "/Applications/Mac Fan Control.app"
   cp -R dist/Fanlet.app /Applications/
   open /Applications/Fanlet.app
   ```

Fanlet 會沿用原本的設定檔與「登入時啟動」。舊的設定檔只會讀取、不會更動，第一次儲存後改用新的位置。在 Fanlet 切換或儲存過一次設定檔之後，才可以刪除 `~/Library/Application Support/mac-fan-control`，太早刪除會遺失原本的設定。

## 解除安裝

1. 在選單列取消勾選「登入時啟動」，再選「結束並恢復自動」。
2. 移除背景服務，這也會刪除它的記錄檔：

   ```bash
   sudo "/Applications/Fanlet.app/Contents/MacOS/fanlet" uninstall
   ```

3. 將「應用程式」裡的 Fanlet 丟到垃圾桶。
4. 不需要保留設定的話，再刪除 `~/Library/Application Support/fanlet`；如果是從 Mac Fan Control 換過來的，也刪除同一處的 `mac-fan-control`，否則重新安裝時會再讀到舊設定。

## 疑難排解

先執行 `fanlet status` 查看背景服務狀態。更多細節在背景服務的記錄檔 `/var/log/fanlet.log`。

| 狀況 | 處理方式 |
|---|---|
| 顯示「背景服務版本不符，請重新安裝」 | 重新執行 `sudo ./target/release/fanlet install` |
| 顯示「Macs Fan Control 正在執行，已停止控制」 | 結束 Macs Fan Control，控制會自動恢復 |
| 顯示「風扇設定被其他程式改寫，已停止控制」 | 關閉另一個程式的風扇控制，再把設定檔切到「自動」後切回來 |
| 顯示「另一個用戶端正在控制風扇」 | 結束正在執行的 `set` 指令 |
| 剛恢復自動就再次啟用，風扇沒有馬上轉 | 屬於正常現象，SMC 大約需要 10–12 秒才會重新啟動風扇 |

## 運作原理

```text
選單列 App ─┐
設定視窗   ─┼─ Unix socket ─> 背景服務（root）─> AppleSMC ─> 風扇
指令列     ─┘
```

背景服務每秒讀取溫度、計算目標轉速並寫入 SMC，是唯一會寫入的程式。選單列 App 負責送出使用中的設定檔，設定視窗則只修改設定檔案。

SMC 的控制方式來自對 Macs Fan Control 1.5.23 的靜態分析與實機測試，整理在 [docs/reverse-engineering.md](docs/reverse-engineering.md)（英文）。本專案是重新設計的獨立實作，沒有使用原程式的程式碼或資源。

## 開發

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

每個 PR 都會由 GitHub Actions 在 macOS 上執行以上檢查，並打包 App。到該次執行頁面下方的 Artifacts 就能下載 zip（需要登入 GitHub，保留 90 天）。這是測試用的版本，沒有經過 Apple 公證，解壓縮後要先解除隔離才能開啟：

```bash
xattr -dr com.apple.quarantine "Fanlet.app"
```

| 檔案 | 內容 |
|---|---|
| `src/smc.rs` | 讀寫 AppleSMC、感測器清單 |
| `src/control.rs` | 曲線計算與過熱保護 |
| `src/config.rs` | 設定檔的格式與驗證 |
| `src/daemon.rs` | 背景服務 |
| `src/ipc.rs` | 背景服務與用戶端的通訊 |
| `src/install.rs` | 安裝、解除安裝與登入時啟動 |
| `src/tray.rs`、`src/icon.rs` | 選單列與圖示 |
| `src/window.rs`、`src/theme.rs` | 設定視窗與配色 |
| `assets/` | App 圖示與 README 圖片 |

想支援其他機型，需要先確認該機型的風扇 key 與感測器清單，再修改 `src/smc.rs`。不同機型的 key 可能不同，請不要只是移除機型檢查。

## 授權

本專案採用 [MIT 授權](LICENSE)，可以自由使用、修改與散布，包括商業用途，但需要保留著作權與授權聲明。

本專案與 Apple Inc. 以及 Macs Fan Control 的開發者 CrystalIDEA 沒有任何關係，提及的名稱與商標屬於各自的擁有者。
