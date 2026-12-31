@extends('layouts.app')

@section('title', $board->name)

@section('content')
<h1>{{ $board->name }}</h1>
<div class="board" data-board="{{ $board->id }}">
@foreach ($statuses as $status)
<section>
<h2>{{ $status }}</h2>
<ul data-status="{{ $status }}">
@foreach ($columns->get($status, []) as $task)
<li id="task-{{ $task->id }}"><span class="title">{{ $task->title }}</span> <span class="assignee">{{ $task->assignee_name }}</span></li>
@endforeach
</ul>
</section>
@endforeach
</div>
@endsection
