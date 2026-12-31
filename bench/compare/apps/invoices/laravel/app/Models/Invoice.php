<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Attributes\Scope;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Database\Eloquent\Model;
use Illuminate\Database\Eloquent\Relations\BelongsTo;
use Illuminate\Database\Eloquent\Relations\HasMany;

class Invoice extends Model
{
    public $timestamps = false;

    protected $guarded = [];

    public function customer(): BelongsTo
    {
        return $this->belongsTo(Customer::class);
    }

    public function lines(): HasMany
    {
        return $this->hasMany(Line::class);
    }

    /**
     * The invoices of one user.
     */
    #[Scope]
    protected function ownedBy(Builder $query, int $owner): void
    {
        $query->where('invoices.owner_id', $owner);
    }

    /**
     * The columns of the list, with the customer's name joined in.
     */
    #[Scope]
    protected function withCustomer(Builder $query): void
    {
        $query->join('customers', 'customers.id', '=', 'invoices.customer_id')
            ->select('invoices.id', 'invoices.status', 'invoices.total', 'invoices.created_ms', 'customers.name as customer_name');
    }
}
