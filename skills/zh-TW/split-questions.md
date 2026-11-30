# 拆題：把一頁拆成可核對的小題

目標：把來源頁面的每一個小題變成獨立的裁圖，先人工核對，再寫成內容項目。不要憑空補題幹或答案。

## 步驟

1. 準備該頁的原始渲染圖。若是 PDF，先記下該頁的 `MediaBox` 尺寸與 `/Rotate`；裁圖指令需要這兩項，不會自己 rasterize PDF。
2. 用顯示後的座標框出一個小題。數值在 `0..=1` 時視為正規化座標；較大的數值視為顯示頁面的單位。
3. 裁完立刻拼成核對表。表格的索引會畫在每格左上角，依序對應 `--input` 的順序。
4. 只有核對表看起來正確，才把裁圖與題目寫進工作區，並執行 `check`。

## 指令

```sh
# 從 60x40 的頁面渲染圖裁出一個小題
reinforce-kit crop --input page.png --out crop-a.png \
  --page 2 --bbox '0.1,0.1,0.6,0.6' --page-size 60x40 --json

# 旋轉頁：/Rotate 90 時，bbox 仍用讀者看到的座標
reinforce-kit crop --input page.png --out crop-rotated.png \
  --page 1 --bbox '0,0,0.5,0.5' --page-size 60x40 --rotate 90 --json

# 把兩張裁圖放入同一張核對表
reinforce-kit sheet --input crop-a.png --input crop-rotated.png \
  --out sheet.png --columns 2 --json

# 寫入內容後驗證
reinforce-kit check <workspace> --json
```

`crop` 的 JSON 包含 `source_box`（原始渲染圖中的像素框）、`output_width` 與 `output_height`。核對表與原圖解析度不同時，先看這幾個欄位，不要猜測裁切位置。

## 停止條件

- 頁面渲染圖的長寬比與頁面包圍盒不符：`crop` 會以 exit code 3 拒絕。先重新產生正確的頁面圖。
- bbox 超出頁面、倒置或為零面積：修正座標後再試。
- 核對表中有空白、截斷或跨題的格子：回到來源頁面重框，不要直接在內容裡補字。
