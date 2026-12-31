<?php

namespace App\Models;

use App\Models\Concerns\HasOwner;
use Illuminate\Database\Eloquent\Model;

class Order extends Model
{
    use HasOwner;
}
