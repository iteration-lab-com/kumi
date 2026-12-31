# One change to a row of another table: `source` names the table, `ref_id` the row.
class LedgerEntry < ApplicationRecord
  self.table_name = "ledger"

  scope :of, ->(record) { where(source: record.class.table_name, ref_id: record.id) }
end
