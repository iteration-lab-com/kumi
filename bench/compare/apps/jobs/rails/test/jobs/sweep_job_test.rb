require "test_helper"

class SweepJobTest < ActiveJob::TestCase
  test "the sweep marks exactly the accounts last seen before the cut-off and records one row with their number" do
    before = Sweep.now_ms
    assert_difference -> { Sweep.count }, 1 do
      SweepJob.perform_now
    end
    assert_equal [ accounts(:gone).id, accounts(:long_gone).id ], Account.where(dormant: 1).order(:id).ids
    assert_equal 2, Sweep.last.marked
    assert_includes before..Sweep.now_ms, Sweep.last.ran_ms
  end

  test "a second sweep marks none and records a row with 0" do
    2.times { SweepJob.perform_now }
    assert_equal [ 2, 0 ], Sweep.order(:id).pluck(:marked)
    assert_equal 2, Account.where(dormant: 1).count
  end
end
