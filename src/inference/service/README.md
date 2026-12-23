# The inference service

A model can take a while to load. A person who asks for a model needs to
know both that the machine accepted the request and whether the model is
ready for a generation. Those questions have separate answers.

Start with [the declaration](declaration.yaml). Then follow [the service](src/main.rs)
from the configuration for a model to the reported state. It finds the
models partition through storage records, checks the requested file and
prepares the model. A program asking for a generation can observe the
result independently.

## Why model execution lives here

The node needs working storage to load a model. Storage must be able to
open even when a model is missing. [The dependency rules](../../../docs/04-dependencies.md)
keep that direction explicit in the build. The [inference guide](../README.md)
shows how computation can move to a GPU helper.
