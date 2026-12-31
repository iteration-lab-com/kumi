class SignupsController < ApplicationController
  skip_before_action :require_actor

  rescue_from ActiveRecord::RecordNotUnique do
    render json: { error: "taken", message: "That email address already has an account." }, status: :conflict
  end

  def create
    now = Account.now_ms
    account = Account.new(**signup_params, created_ms: now, last_seen_ms: now, welcomed: 0, dormant: 0)
    account.validate!
    # The job is queued inside the transaction: Solid Queue keeps it in this database, so the
    # account and its job are committed together or not at all.
    Account.transaction do
      raise ActiveRecord::RecordNotUnique if Account.exists?(email: account.email)
      account.save!(validate: false)
      WelcomeJob.perform_later(account.id)
    end
    render json: { id: account.id }
  end

  private
    def signup_params
      params.expect(signup: [ :email, :name ]).to_h.symbolize_keys
    end
end
