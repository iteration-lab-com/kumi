# Run at every start of the server (run.sh), so it must do nothing the second time:
#
#   User.find_or_create_by!(email: "ada@example.com") { |user| user.name = "Ada" }
