class ReportsController < ApplicationController
  def create
    report = nil
    Report.transaction do
      account = Account.where(id: actor_id).find(params[:account_id])
      report = account.reports.create!(status: "queued", queued_ms: Report.now_ms, runs: 0)
      ReportJob.perform_later(report.id)
    end
    render json: { id: report.id }
  end

  def show
    report = Report.where(account_id: actor_id).find(params[:id])
    render json: { id: report.id, status: report.status, orders: report.orders, total: report.total }
  end
end
