import DefaultTheme from 'vitepress/theme'
import FleetDiagram from './FleetDiagram.vue'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('FleetDiagram', FleetDiagram)
  },
}
