require "test_helper"

module ApplicationCable
  class ConnectionTest < ActionCable::Connection::TestCase
    test "a signed-in caller opens the cable" do
      connect headers: { "x-kumi-actor" => "7:user" }
      assert_equal 7, connection.actor_id
    end

    test "a signed-out caller is refused the cable" do
      assert_reject_connection { connect }
    end
  end
end
