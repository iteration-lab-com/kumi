class InvoicesController < ApplicationController
  def index
    limit = params.fetch(:limit, "20")
    raise ActionController::BadRequest, "limit: must be from 1 to 100" unless limit.is_a?(String) && limit.match?(/\A\d+\z/) && limit.to_i.between?(1, 100)

    invoices = Invoice.owned_by(actor_id).with_customer.order(id: :desc).limit(limit.to_i)
    render json: { invoices: invoices.map { |invoice|
      { id: invoice.id, status: invoice.status, total: invoice.total, created_ms: invoice.created_ms, customer_name: invoice.customer_name }
    } }
  end

  def show
    @invoice = Invoice.owned_by(actor_id).with_customer.find(params[:id])
    @lines = @invoice.lines.with_amount.order(:id)

    respond_to do |format|
      format.json do
        render json: {
          invoice: {
            id: @invoice.id, status: @invoice.status, total: @invoice.total, created_ms: @invoice.created_ms,
            customer_name: @invoice.customer_name, customer_email: @invoice.customer_email
          },
          lines: @lines.map { |line|
            { id: line.id, description: line.description, quantity: line.quantity, unit_price: line.unit_price, amount: line.amount }
          }
        }
      end
      format.html
    end
  end
end
