---
name: untested-rules-audit
description: 1.12 rules in the Module without a unit test, filed as issues 2091 to 2094
metadata:
  type: project
---

On 2026-12-21 the user asked for an audit of small 1.12 rules in `module/src` that no unit test covers. Four are filed: #2091 rest cities, #2092 fatigue, #2093 breath, #2094 drunk value. None is started.

**Why:** refactors before 0.2 touch these files.
