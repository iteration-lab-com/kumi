class ReportJob < ApplicationJob
  def perform(report_id)
    Report.transaction do
      report = Report.find_by(id: report_id) or return
      orders, total = Order.where(account_id: report.account_id).pick(Arel.sql("COUNT(*)"), Arel.sql("COALESCE(SUM(amount), 0)"))
      report.update!(orders: orders, total: total, status: "done", done_ms: Report.now_ms, runs: report.runs + 1)
    end
  end
end
