class LinesController < ApplicationController
  def create
    invoice = line = nil
    Invoice.transaction do
      invoice = Invoice.owned_by(actor_id).find(params[:invoice_id])
      line = invoice.lines.create!(line_params)
      invoice.update!(total: invoice.lines.sum("quantity * unit_price"))
    end
    render json: { id: invoice.id, line_id: line.id, total: invoice.total }
  end

  private
    def line_params
      params.expect(line: [ :description, :quantity, :unit_price ])
    end
end
