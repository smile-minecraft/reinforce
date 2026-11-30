# 答案紀律：改寫時守住答案與依據

目標：讓批次改寫只改變允許變更的敘述，不悄悄改掉答案、接受答案、判分方式或驗證狀態。

## 做法

1. 改寫前先建立快照。快照記錄 `content/` 與 `assets/` 下每個檔案的 SHA-256，以及各實體的鎖定欄位。
2. 改寫完成後執行 `compare`。它會逐欄比對；`answer`、`accepted_answers`、`answer_source_kind`、`answer_basis`、`question_type`、`grading_mode`、`verification` 等欄位一有變動就列出檔案與欄位，並以 exit code 1 結束。
3. 一般文字改寫會出現在 `changed_files`，但不會讓 `compare` 失敗。這是預期行為。
4. 若確實需要改答案，把它當成獨立的、可稽核的變更：先取得來源證據，再修改，並在提交說明中寫清楚原因。

## 指令

```sh
# 改寫前
reinforce-kit snapshot --workspace <workspace> --out before.json --json

# 改寫內容檔之後
reinforce-kit compare --workspace <workspace> --snapshot before.json --json

# 最後仍要通過工作區檢查
reinforce-kit check <workspace> --json
```

`compare` 成功時 `ok` 為 `true`、exit code 為 0；鎖定欄位被改動時 `ok` 為 `false`、`locked_changes` 列出 `檔案:欄位`，exit code 為 1。

## 不自作主張的邊界

- 不要為了讓 `compare` 通過而改寫快照；快照是改寫前的基準。
- 不要把答案放進 Markdown 中文句；答案只放在結構化欄位，並用 `answer_basis` 說明依據。
- 來源不明時，保留原本答案並標記待人工確認，不要把推測寫成已驗證。
