class ApplicationController < ActionController::Base
  Forbidden = Class.new(StandardError)

  # A refusal because of the state a record is in: `raise Conflict.new("ticket_closed", "This ticket is closed.")`.
  class Conflict < StandardError
    attr_reader :code

    def initialize(code, message)
      @code = code
      super(message)
    end
  end

  # Callers are identified by a header on every request, not by a session cookie, so there is no forgery to protect from.
  skip_forgery_protection

  before_action :require_actor

  rescue_from Forbidden do
    render json: { error: "forbidden", message: "You may not do this." }, status: :forbidden
  end

  rescue_from Conflict do |error|
    render json: { error: error.code, message: error.message }, status: :conflict
  end

  rescue_from ActiveRecord::RecordNotFound do
    render json: { error: "not_found", message: "Not found." }, status: :not_found
  end

  rescue_from ActiveRecord::RecordInvalid, ActionController::ParameterMissing, ActionController::BadRequest,
    ActionDispatch::Http::Parameters::ParseError do |error|
    render json: { error: "invalid", message: error.message }, status: :unprocessable_content
  end

  private
    attr_reader :actor

    # The signed-in user, read from `x-kumi-actor: <user id>:<role>`, whose role has to be one of `User::ROLES`.
    def require_actor
      id, role = request.headers["x-kumi-actor"].to_s.match(/\A(\d+):(\w+)\z/)&.captures
      @actor = User.find_by(id: id) if id
      return render json: { error: "unauthorized", message: "Sign in to continue." }, status: :unauthorized unless actor

      raise Forbidden unless role.in?(User::ROLES)
      actor.role = role
    end

    # `before_action -> { require_role "agent", "admin" }`
    def require_role(*roles)
      raise Forbidden unless actor.role.in?(roles)
    end
end
