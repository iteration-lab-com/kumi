namespace :g01 do
  post "s003/:id", to: "s003#create", as: :s003
  post "s004/:id", to: "s004#create", as: :s004
  post "s005/:id", to: "s005#create", as: :s005
end
