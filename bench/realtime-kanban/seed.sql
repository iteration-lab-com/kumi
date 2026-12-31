INSERT OR IGNORE INTO teams (id, slug, name, created_at) VALUES
    (1, 'acme', 'Acme Operations', 1734500000000),
    (2, 'globex', 'Globex Logistics', 1734500000000);

INSERT OR IGNORE INTO users (id, email, name, avatar_color, created_at) VALUES
    (1, 'ada@acme.test', 'Ada Lindqvist', '#2563eb', 1734500000000),
    (2, 'bo@acme.test', 'Bo Sorensen', '#059669', 1734500000000),
    (3, 'clara@acme.test', 'Clara Holm', '#7c3aed', 1734500000000),
    (4, 'devon@globex.test', 'Devon Mercer', '#d97706', 1734500000000);

INSERT OR IGNORE INTO team_members (team_id, user_id, role) VALUES
    (1, 1, 'admin'),
    (1, 2, 'member'),
    (1, 3, 'viewer'),
    (2, 4, 'admin');

INSERT OR IGNORE INTO boards (id, team_id, slug, name, created_at) VALUES
    (1, 1, 'erp-ops', 'ERP Operations Pipeline', 1734500000000),
    (2, 2, 'freight-ops', 'Freight Dispatch Board', 1734500000000);

INSERT OR IGNORE INTO columns (id, board_id, slug, name, position, wip_limit) VALUES
    (1, 1, 'backlog', 'Backlog', 0, 0),
    (2, 1, 'in_progress', 'In Progress', 1, 8),
    (3, 1, 'review', 'Review', 2, 6),
    (4, 1, 'done', 'Done', 3, 0),
    (5, 2, 'backlog', 'Intake', 0, 0),
    (6, 2, 'in_progress', 'In Transit', 1, 5),
    (7, 2, 'review', 'Customs', 2, 5),
    (8, 2, 'done', 'Cleared', 3, 0);

INSERT OR IGNORE INTO cards (id, team_id, board_id, column_id, title, description, priority, assignee_id, position, version, created_at, updated_at, client_sent_at) VALUES
    (1, 1, 1, 1, 'INV-4821 Reconcile Q4 Nordic VAT ledger', 'Cross-check reverse-charge VAT entries across 142 supplier invoices before monthly filing.', 'urgent', 1, 0, 1, 1734500001000, 1734500001000, 0),
    (2, 1, 1, 1, 'PO-9014 Approve steel supplier framework renewal', 'Annual volume rebate tier increases from 4.5% to 6.0% above 120 metric tons.', 'high', 2, 1, 1, 1734500002000, 1734500002000, 0),
    (3, 1, 1, 1, 'HR-312 Onboard Aarhus warehouse shift lead', 'Provision ERP role, scanner credentials, and payroll cost center allocation.', 'medium', 1, 2, 1, 1734500003000, 1734500003000, 0),
    (4, 1, 1, 1, 'AUD-119 Archive FY25 depreciation schedules', 'Verify asset register roll-forward and lock closed fiscal periods.', 'low', 2, 3, 1, 1734500004000, 1734500004000, 0),
    (5, 1, 1, 2, 'SHIP-7740 Reroute Hamburg container customs hold', 'Missing phytosanitary annex on bill of lading #BL-88210; broker awaiting upload.', 'urgent', 2, 0, 1, 1734500005000, 1734500005000, 0),
    (6, 1, 1, 2, 'BILL-2041 Automated SEPA batch settlement run', '38 vendor payouts totaling EUR 184,920 queued for dual-approval release.', 'high', 1, 1, 1, 1734500006000, 1734500006000, 0),
    (7, 1, 1, 2, 'CRM-618 Sync enterprise renewal quotes to ledger', 'Map multi-year deferred revenue schedule into monthly recognition buckets.', 'medium', 2, 2, 1, 1734500007000, 1734500007000, 0),
    (8, 1, 1, 2, 'WH-450 Cycle-count Zone B cold-storage pallets', 'Resolve 12-unit variance reported by morning barcode reconciliation.', 'medium', 1, 3, 1, 1734500008000, 1734500008000, 0),
    (9, 1, 1, 3, 'TAX-509 Sign off payroll withholding reconciliation', 'Confirm social security accruals match bank clearing statements.', 'high', 1, 0, 1, 1734500009000, 1734500009000, 0),
    (10, 1, 1, 3, 'CTR-883 Legal review of SaaS DPA addendum', 'Sub-processor list updated for EU bare-metal hosting cluster.', 'medium', 2, 1, 1, 1734500010000, 1734500010000, 0),
    (11, 1, 1, 3, 'INV-4819 Credit note for damaged pallet #P-331', 'Customer photo evidence verified; issue partial credit note for DKK 14,200.', 'high', 2, 2, 1, 1734500011000, 1734500011000, 0),
    (12, 1, 1, 3, 'OPS-290 Rotate production S3 backup credentials', 'Dual-key rotation with zero downtime and verified restore checksum.', 'low', 1, 3, 1, 1734500012000, 1734500012000, 0),
    (13, 1, 1, 4, 'INV-4790 Close November bank statement imports', 'All 1,412 bank feed lines matched to ledger vouchers with zero suspense balance.', 'medium', 1, 0, 1, 1734500013000, 1734500013000, 0),
    (14, 1, 1, 4, 'SHIP-7701 Confirm Gothenburg express pallet delivery', 'Signed POD attached and freight surcharge reconciled.', 'low', 2, 1, 1, 1734500014000, 1734500014000, 0),
    (15, 1, 1, 4, 'SEC-104 Quarterly RBAC access attestation', 'Verified viewer/member/admin separation across all active tenant workspaces.', 'medium', 1, 2, 1, 1734500015000, 1734500015000, 0),
    (16, 1, 1, 4, 'FIN-602 Publish monthly board cash-flow pack', 'Consolidated P&L, AR aging, and 13-week liquidity forecast delivered.', 'high', 2, 3, 1, 1734500016000, 1734500016000, 0),
    (17, 2, 2, 5, 'FRT-101 Globex private manifest verification', 'Tenant-isolated card that Acme users must never see.', 'high', 4, 0, 1, 1734500017000, 1734500017000, 0);

INSERT OR IGNORE INTO card_comments (id, team_id, card_id, author_id, body, created_at, client_sent_at) VALUES
    (1, 1, 1, 1, 'Exported trial balance; 3 supplier invoices still missing VAT IDs.', 1734500020000, 0),
    (2, 1, 5, 2, 'Broker confirmed updated annex will clear customs before 16:00 CET.', 1734500021000, 0);

INSERT OR IGNORE INTO audit_log (id, team_id, board_id, card_id, actor_id, action, detail, created_at) VALUES
    (1, 1, 1, 1, 1, 'board.seeded', 'Initialized ERP Operations Pipeline with 16 cards', 1734500022000);
