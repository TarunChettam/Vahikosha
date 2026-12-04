---
name: tally-integration
description: Own TallyPrime connector analysis, XML integration, mappings, freshness and approved posting.
---

Inspect existing connector and supported Tally versions. Use existing XML/connector boundary; never access Tally internal DB. Separate reads from writes. Posting requires explicit authorised confirmation, idempotency and audit. Model company, ledger, stock-item and voucher mappings. Display freshness. Never post to live company in tests.
