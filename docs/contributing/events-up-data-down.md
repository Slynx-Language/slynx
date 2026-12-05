# Event propagation

The idea on slynx to make the event propagation is pretty weird and yes will allow aliasing, since components are structures intended for so. The goal is pretty simple:

A component don't do anything on its own related to the data from the parent. For example:

```slx
component Counter {
  enum CounterEvent {Increase, Decrease}
  callback onIncrease(): CounterEvent;
  in count: sint32;
  Button {
    text: "Increase",
    onClick(){
      onIncrease()
    }
  }
  
}
```

The goal here is to 'callback' be a pure function that receives the Counter and the parent but with a non mutable borrow. This is intended to make the counter obligated to return an event the parent can handle.
So the code of any parent'd be such as:

```slx
component MyApp {
  prop value = 0;
  Counter {
    count: value,
    onIncrease():Counter.CounterEvent {Counter.CounterEvent.Increase},
  }
  @eventHandler()
  pub fn handleCounter(&mut self, event: Counter.CounterEvent): void {
    switch(event) {
      Counter.CounterEvent.Increase -> value += 1,
      Counter.CounterEvent.Decrease -> value -= 1,
    };
  }
}
```

Then a component'd have N event handlers.
I think this is the best approach, mainly cause these events can be implemented independently of what target, since they are basically enums.
Internally what'd happen is simply that Counter receives a pointer to a function, and this function, since is provided by the parent can be 'monomorphized' to handle the parent's type. For example, it could be rewritten
as:

```
struct Counter {
  enum CounterEvent {Increase,Decrease};
  type OnIncreaseCallback = Fn(&Self)->CounterEvent; 
  onIncrease: OnIncreaseCallback, 
  count: i32,
  button: Button,

  pub func new(count: i32, onIncrease: OnIncreaseCallback)->Self {
    Self {
      count: count,
      onIncrease: onIncrease,
      button: Button.new().onClick() { self.onIncrease() }
    }
  }
  pub func onIncrease(&self) {
    self.onIncrease(self);
  }
}

struct MyApp {
  value: i32 = 0,
  counter: Counter,

  pub func counterOnIncreaseBody(): Counter.CounterEvent.Increase {
    Counter.CounterEvent.Increase
  }
  
  pub func counterOnIncrease(): Counter.OnIncreaseCallback {
    |c: Counter| {
      let parent = c.parent<MyApp>(); //this is specific from target, cant do anything about it. It can be asserted that it gets the parent as MyApp cause, well, the parent is MyApp and we know so ahead of time.
      //The same applies for each component T that has a child K and provides a callback for this one
      let event = Self::counterOnIncreaseBody();
      parent.handleCounter(event);
    }
  }
  pub func handleCounter(&mut self, event: Counter.CounterEvent): void {
    ...
  }
}
```

Well, internally, it will yes be implemented with special operations on the IR so a target that chooses a different approach, such as a queue to be handled on the next frame could simply send it instead of executing
'parent.handleCounter' directly. This is just the way to implement these kind of things.
The main issue on the codebase is simply the 'c.parent<T>()', but this is a thing Slynx cannot handle on its own, or else it would lead to obligating every target to use the same appraoch, when it might not always be
a possibility. 
A JS target might want to implement this with a simple `c.parent` asserting it is `T`(which is safe), and one that a component is a struct and compiles down to binary is able to use pointer arithmetic

## Sending data to the parent

Related to how the data will sent to the parent, there will be operations specifically for components that are:

* setparent
* getparent

Since the parent is able to be retrieved, it is also able to have its methods retrieved. Not necessarily mutating methods
but if a parent provides an mpsc where it accepts events, then a child should be able to get it internally.
For example, instead of calling directly the parent method with the event, it could be simply get the parent and
send it a command. This is containing only this for getting and to set the parent because it makes it more flexible
for the backends to implement their own implementations on how the UI internal is implemented.
If some backend prefers using structs on binary, such as
```rs
struct Component {
  box: MyBoxComponent
}

impl EventSender<MyBoxEvent> for MyBoxComponent {
  pub fn send_event<Parent>(&self, event: MyBoxEvent) where Parent: EventHandler<MyBoxEvent> {
    //its able to be retrieved from comptime, just forgot how
    let parent = self.get_parent::<Parent>();
    parent.recv(event);
  }
}
```

its possible, and for some which prefers something like DOD it is also possible

```rs
struct Component {
  parent: Option<ComponentId>
  child: ComponentId
}
impl Component {
  pub fn on_click<Parent>(&self) {
    if let Some(parent) = self.parent {
      uigraph.get::<Parent>(parent).do_shit();
    }
  }
}
```

The unique possibility is that a component might be able to have a parent. Maybe, on future, except by root components
which, for being root, are specifically intended to not have any parent
