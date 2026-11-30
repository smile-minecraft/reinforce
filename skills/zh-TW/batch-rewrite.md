# 批次改寫：可重跑的安全流程

目標：一次改寫多個內容檔，同時證明沒有動到鎖定欄位，並留下可重跑的驗證步驟。

## 流程

1. 建立快照：`snapshot --workspace <workspace> --out before.json --json`。
2. 只改寫需要改善的文字欄位。保持檔名、參考鍵與答案欄位不動。
3. 執行 `compare`。exit code 1 代表鎖定欄位被改動或檔案被移除；先看 `locked_changes` 與 `errors`，不要直接覆寫快照。
4. 通過比對後執行 `check`；需要產出 bundle 時再執行 `build`。
5. 重跑一次 `compare`。同一個快照可以重複使用，結果應該收斂到同一個結論。

## 指令

```sh
reinforce-kit snapshot --workspace <workspace> --out before.json --json
# 在這裡批次改寫 content/ 下的 TOML
reinforce-kit compare --workspace <workspace> --snapshot before.json --json
reinforce-kit check <workspace> --json
reinforce-kit build <workspace> --out <bundle-dir> --json
```

## 判讀

- `changed_files`：內容有變，但不一定有問題。
- `added_files`：新增檔案；快照沒有基準，不算失敗。
- `removed_files` 與 `locked_changes`：需要處理。`errors` 會給出檔案、欄位與新舊值。
- `ok: false` 搭配 exit code 1 是比較失敗，不是程式崩潰；exit code 3 表示路徑或快照格式有問題。

## 不要這樣做

- 不要在同一批次裡「順手」改答案或驗證狀態。
- 不要刪掉快照來掩蓋差異。
- 不要把工作用的絕對路徑或個人資料寫進提交訊息；技能文件與範例只用相對路徑與明顯的佔位符。
