---
name: "SCRATCH-stdlib-data"
description: "Early scratchpad ideas for a future stdlib data module covering CSV/JSON parsing and serialization, plus data operations on collections."
tags:
  - "yinz-compiler"
created_at: "2026-05-12"
updated_at: "2026-07-01"
status: "active"
author: "patrick"
metadata:
  type: "scratchpad"
---

# Standard Library — Data Analysis & Processing

---

## CSV

```
let data = csv.parse(file.read(`sales.csv`))
let typed = csv.parseAs<SalesRecord>(file.read(`sales.csv`))
```

---

## JSON

```
let parsedJson = json.parse(content)
let typed = json.parseAs<Config>(content)
let output = json.stringify(data)
let pretty = json.stringify(data, indent: 2)
```

---

## Data Operations on Collections

```
let records = csv.parseAs<SalesRecord>(file.read(`data.csv`))
let q4 = records.filter(r => r.quarter == `Q4`)
let sorted = q4.sort(r => r.revenue, desc)
let revenues = q4.map(r => r.revenue)
let total = revenues.sum()
let avg = revenues.average()

let byRegion = records.groupBy(r => r.region)
```

Note: `.sum()`, `.average()` and `.median()` are collection methods available on `Array<Number>` / `FixedArray<Number>`. They are the one home for sums and averages: `math` and `stats` have no `sum`, `average`, `mean` or `median` of their own.

---

## Expansion Candidates

- YAML parsing
- TOML parsing
- XML parsing
- Parquet file support
- Data frame type (like pandas DataFrame)
- Pivot table operations
- SQL-like query syntax over in-memory data
- Excel file read/write
- Data validation and schema enforcement
- Streaming parsers for large files
