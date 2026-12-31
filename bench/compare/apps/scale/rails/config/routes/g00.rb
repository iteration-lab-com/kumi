namespace :g00 do
  post "s000/:id", to: "s000#create", as: :s000
  post "s001/:id", to: "s001#create", as: :s001
  post "s002/:id", to: "s002#create", as: :s002
end
