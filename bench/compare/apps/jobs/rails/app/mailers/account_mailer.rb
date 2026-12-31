class AccountMailer < ApplicationMailer
  def welcome
    @account = params[:account]
    headers["X-Account"] = @account.id.to_s
    mail to: @account.email, subject: "Welcome, #{@account.name}"
  end
end
