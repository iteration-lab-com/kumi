class PingController < ApplicationController
  skip_before_action :require_actor

  def show
    render json: { ok: true }
  end
end
