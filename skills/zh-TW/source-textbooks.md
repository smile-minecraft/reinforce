# 原文書頁：裁圖、圖釘與授權紀錄

目標：從有授權的原文書或題本取得頁面證據，保留頁碼與幾何資訊，不把教材內容抄進技能文件。

## 做法

1. 只使用有合法授權的來源。建立資源時照工作區既有欄位填寫 `license`、`attribution_notice`；不要偽造授權。
2. 記錄頁面渲染圖的實際尺寸，以及原頁的 `MediaBox` 與 `/Rotate`。`crop --page-size` 接收未旋轉的頁面尺寸，`--rotate` 接收 `/Rotate` 的值；bbox 用讀者看到的座標。
3. 大量裁圖先用 `sheet` 核對順序與邊界。
4. 需要互動圖釘時，準備標記座標或遮罩框，再用 `pins` 產生區塊。標記圖與底圖的像素尺寸必須完全相同；不同時指令會拒絕並指出兩個尺寸。

## 指令

```sh
reinforce-kit crop --input page.png --out crop-a.png \
  --page 2 --bbox '20,10,40,30' --page-size 60x40 --json

reinforce-kit sheet --input crop-a.png --out sheet.png --columns 1 --json

reinforce-kit pins --markers markers.json \
  --base-image page.png --overlay-image page.png \
  --base-id 01a21714-c98c-7bfe-8cf8-a60b84573f56 \
  --overlay-id 01a21714-c98c-78d5-8550-3d0928b9c9d1 --json
```

`markers.json` 可以是陣列，也可以是 `{ "pins": [...] }`。每筆至少要有 `term_primary`，以及 `x`/`y` 或 `rect`；數值在 `0..=1` 時視為正規化座標，其他數值視為底圖像素。`pins` 產生的區塊會通過 `reinforce-core` 的參考驗證；若標記圖尺寸不符，exit code 為 1，`errors[0].field` 為 `overlay_resource_id`。

## 禁止事項

- 不要把受版權保護的頁面文字、解答或整頁影像貼進技能文件、範例或提交訊息。
- 不要宣稱來源為原創，除非它真的是原創；來源不明就留在草稿狀態。
- 不要用不同尺寸的遮罩圖覆蓋底圖後勉強縮放；重新對齊或重新產生標記圖。
