class SweepJob < ApplicationJob
  CUTOFF_MS = 1_787_408_000_000 # 30 days before T0 of the seed

  def perform
    Account.transaction do
      marked = Account.where(dormant: 0, last_seen_ms: ...CUTOFF_MS).update_all(dormant: 1)
      Sweep.create!(ran_ms: Sweep.now_ms, marked: marked)
    end
  end
end
