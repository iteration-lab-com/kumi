module G00
  # POST /g00/s001/:id: adjust a row in contracts and post the change to the ledger.
  class S001Controller < ApplicationController
    MIN_AMOUNT = -1001
    MAX_AMOUNT = 100001
    MAX_NOTE = 200

    def create
      amount, note = params[:amount], params[:note]
      raise ActionController::BadRequest, "amount: must be from #{MIN_AMOUNT} to #{MAX_AMOUNT}" unless amount.is_a?(Integer) && amount.between?(MIN_AMOUNT, MAX_AMOUNT)
      raise ActionController::BadRequest, "note: must be text of at most #{MAX_NOTE} characters" unless note.is_a?(String) && note.length <= MAX_NOTE
      return render json: { error: "zero_amount", message: "The change must not be zero." }, status: :unprocessable_content if amount.zero?

      contract = entries = nil
      Contract.transaction do
        contract = Contract.owned_by(actor_id).find(params[:id])
        contract.update!(amount: contract.amount + amount)
        LedgerEntry.create!(source: "contracts", ref_id: contract.id, amount: amount, note: note)
        entries = LedgerEntry.of(contract).count
      end
      render json: { id: contract.id, total: contract.amount, entries: entries }
    end
  end
end
