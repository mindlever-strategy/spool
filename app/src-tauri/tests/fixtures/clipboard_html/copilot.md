## Quick SQL tip

Use an index for `WHERE` filters.

- Create it once
- Check the plan

```sql
CREATE INDEX idx_name ON users(name);
```

| Query | Time |
| --- | --- |
| Before | 120 ms |
| After | 3 ms |

인덱스는 읽기를 빠르게 합니다.