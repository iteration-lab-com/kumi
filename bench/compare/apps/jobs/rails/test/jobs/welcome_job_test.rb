require "test_helper"

class WelcomeJobTest < ActiveJob::TestCase
  test "the welcome job sends one mail with the sender, recipient, subject, header and text of the specification, and sets welcomed" do
    assert_emails 1 do
      WelcomeJob.perform_now(accounts(:ada).id)
    end
    mail = ActionMailer::Base.deliveries.last
    assert_equal [ "welcome@example.com" ], mail.from
    assert_equal [ "ada@example.com" ], mail.to
    assert_equal "Welcome, Ada", mail.subject
    assert_equal "1", mail["X-Account"].value
    assert_equal "Hello Ada, your account 1 is ready.", mail.body.to_s.strip
    assert_not mail.multipart?
    assert_equal 1, accounts(:ada).reload.welcomed
  end
end
