class WelcomeJob < ApplicationJob
  def perform(account_id)
    account = Account.find_by(id: account_id) or return
    AccountMailer.with(account: account).welcome.deliver_now
    account.update!(welcomed: 1)
  end
end
