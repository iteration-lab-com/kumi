class ApplicationController < ActionController::Base
  # Callers are identified by a header on every request, not by a session cookie, so there is no forgery to protect from.
  skip_forgery_protection

  # Changes to the importmap will invalidate the etag for HTML responses
  stale_when_importmap_changes

  before_action :require_actor

  rescue_from ActiveRecord::RecordNotFound do
    render json: { error: "not_found", message: "Not found." }, status: :not_found
  end

  rescue_from ActiveRecord::RecordInvalid, ActionController::ParameterMissing, ActionController::BadRequest,
    ActionDispatch::Http::Parameters::ParseError do |error|
    render json: { error: "invalid", message: error.message }, status: :unprocessable_content
  end

  private
    attr_reader :actor_id

    # The signed-in user, read from `x-kumi-actor: <user id>:user`.
    def require_actor
      @actor_id = request.headers["x-kumi-actor"].to_s[/\A(\d+):/, 1]&.to_i
      render json: { error: "unauthorized", message: "Sign in to continue." }, status: :unauthorized unless @actor_id
    end
end
