class RepliesController < ApplicationController
  def create
    raise Forbidden if params[:internal] == true && actor.customer?

    reply = Ticket.transaction do
      ticket = Ticket.visible_to(actor).find(params[:ticket_id])
      reply = ticket.replies.build(reply_params.merge(author: actor))
      reply.validate!
      raise Conflict.new("ticket_closed", "This ticket is closed.") if ticket.closed?
      reply.save!
      ticket.touch
      reply
    end
    render json: { id: reply.id, ticket_id: reply.ticket_id, internal: reply.internal }, status: :created
  end

  private
    def reply_params
      params.permit(:body, :internal)
    end
end
