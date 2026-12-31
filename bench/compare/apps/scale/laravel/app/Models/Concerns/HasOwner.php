<?php

namespace App\Models\Concerns;

use Illuminate\Database\Eloquent\Builder;

/**
 * What the ten tables with an owner share: no timestamps, an amount that changes, and the rows of one user.
 */
trait HasOwner
{
    public function initializeHasOwner(): void
    {
        $this->timestamps = false;
        $this->mergeFillable(['owner_id', 'amount', 'note']);
    }

    public function scopeOwnedBy(Builder $query, int $owner): void
    {
        $query->where('owner_id', $owner);
    }
}
