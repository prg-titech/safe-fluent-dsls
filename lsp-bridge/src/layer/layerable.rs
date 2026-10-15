use tower::Layer;

pub trait Layerable<S, L: Layer<S>> {
    type Layered;

    fn layer(self, layer: L) -> Self::Layered;
}
