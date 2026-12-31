class TicketsController < ApplicationController
  before_action -> { require_role "customer" }, only: :create

  def index
    limit = params.fetch(:limit, "20")
    raise ActionController::BadRequest, "limit: must be from 1 to 100" unless limit.is_a?(String) && limit.match?(/\A\d+\z/) && limit.to_i.between?(1, 100)

    tickets = Ticket.visible_to(actor).includes(:customer, :assignee).order(id: :desc).limit(limit.to_i)
    if params.key?(:status)
      raise ActionController::BadRequest, "status: must be one of #{Ticket::STATUSES.join(", ")}" unless params[:status].in?(Ticket::STATUSES)
      tickets = tickets.where(status: params[:status])
    end
    render json: { tickets: tickets.map(&:summary) }
  end

  def show
    @ticket = Ticket.visible_to(actor).find(params[:id])
    @replies = @ticket.replies.visible_to(actor).includes(:author).in_order

    respond_to do |format|
      format.json { render json: { ticket: @ticket.details, replies: @replies.map(&:details) } }
      format.html
    end
  end

  def create
    ticket = Ticket.create!({ priority: "normal" }.merge(ticket_params, customer: actor, org_id: actor.org_id, status: "open"))
    render json: { id: ticket.id, status: ticket.status, priority: ticket.priority }, status: :created
  end

  private
    def ticket_params
      params.permit(:subject, :body, :priority).to_h.symbolize_keys
    end
end
